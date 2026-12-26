// Keeps a page to the operator whose session it was opened in. A browser has one session for all its tabs, and another tab can end it or start another operator's. What this page holds by then, on screen, in its forms and in memory, is not that operator's to see.

import type { QueryClient } from "@tanstack/react-query";
import { ApiError, checkBeforeEachChange, type Me } from "@/lib/api";
import { meQuery } from "@/lib/queries";

/** Where the tabs of a browser tell each other whose session it has: the operator's handle, which is public, and nothing else. */
const KEY = "kynes-operator";

/** The operator this page is for, once it knows. */
let operator: string | null = null;

/** Drops all that the page holds, and loads it anew. */
let leave: (to: "/" | "/sign-in") => void = () => {};

// A browser can be set to keep nothing for a page. The session is then only looked up when the page is used again.
function told(): string | null {
  try {
    return localStorage.getItem(KEY);
  } catch {
    return null;
  }
}

function tell(handle: string | null) {
  try {
    if (handle === null) localStorage.removeItem(KEY);
    else localStorage.setItem(KEY, handle);
  } catch {
    // As above.
  }
}

/** Leaves the page when the session is not its operator's any more. `drop` takes everything off the page, at once and without the service. */
export function followSession(queryClient: QueryClient, drop: () => void) {
  leave = (to) => {
    leave = () => {};
    drop();
    window.location.replace(to);
  };

  queryClient.getQueryCache().subscribe((event) => {
    if (event.type !== "updated" || event.action.type !== "success" || event.query.queryKey[0] !== "me") return;
    const found = (event.query.state.data as Me).operator;
    if (operator !== null && operator !== found) return leave("/");
    operator = found;
    tell(found);
  });

  window.addEventListener("storage", ({ key, newValue }) => {
    if (key !== KEY || operator === null || newValue === operator) return;
    leave(newValue === null ? "/sign-in" : "/");
  });

  // The service goes by the browser's session and not by what the page shows. A change is sent only once it is known whose the session is, so that
  // nothing this operator wrote is signed or saved as another's.
  checkBeforeEachChange(async () => {
    if (operator === null) return;
    const now = await queryClient.fetchQuery({ ...meQuery, staleTime: 0, retry: false });
    if (now.operator !== operator) throw new ApiError(401, "signed-out", "Another operator has signed in.");
  });

  // A tab that slept, or came back from the browser's history, may have heard nothing.
  const look = () => {
    if (operator === null || document.visibilityState === "hidden") return;
    const now = told();
    if (now !== null && now !== operator) return leave("/");
    void queryClient.invalidateQueries({ queryKey: meQuery.queryKey });
  };
  window.addEventListener("focus", look);
  window.addEventListener("pageshow", look);
  document.addEventListener("visibilitychange", look);
}

/** The operator signed out, and with that every tab of the browser. */
export function signedOut() {
  tell(null);
  leave("/sign-in");
}

/** The service knows no session for this page. Other tabs keep what they hold, in case the same operator signs in again. */
export function sessionEnded() {
  if (operator !== null) leave("/sign-in");
}
