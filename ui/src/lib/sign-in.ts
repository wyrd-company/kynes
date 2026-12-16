// Everything the interface knows about signing in, in one place: the endpoints of the sign-in part of the HTTP interface, and the reasons a sign-in is refused. The service sends a refused sign-in to `/sign-in?refused=<reason>`.

/** Where the browser goes to sign in. It is a page load, not a request from script, because the provider's pages follow. */
export const SIGN_IN_URL = "/auth/login";

export type Refusal = "missing-claim" | "invalid-handle" | "failed";

export interface RefusalText {
  title: string;
  body: string;
}

/** Why a sign-in was refused, in the operator's words. A reason the interface does not know reads as a failure. */
export function refusalText(reason: string): RefusalText {
  switch (reason) {
    case "missing-claim":
      return {
        title: "Your account has no operator claim",
        body: "Kynes knows each operator by the operator claim of their account, and the account you signed in with has none. Ask whoever runs your sign-in provider to add an operator claim with your handle, then sign in again.",
      };
    case "invalid-handle":
      return {
        title: "Your operator claim is not a handle",
        body: "The operator claim of the account you signed in with is not a valid handle. A handle uses lower-case letters, digits and hyphens, and starts with a letter or a digit. Ask whoever runs your sign-in provider to correct it, then sign in again.",
      };
    default:
      return {
        title: "Signing in did not complete",
        body: "The sign-in provider did not confirm who you are, or the sign-in took too long. Sign in again.",
      };
  }
}
