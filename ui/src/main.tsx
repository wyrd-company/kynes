import { MutationCache, QueryCache, QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { RouterProvider } from "@tanstack/react-router";
import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { ApiError } from "@/lib/api";
import { followSession, sessionEnded } from "@/lib/session";
import { createAppRouter } from "@/router";
import "./index.css";

// A session that ends while the interface is open sends the browser to sign in again.
function onError(error: unknown) {
  if (error instanceof ApiError && error.signedOut) sessionEnded();
}

const queryClient: QueryClient = new QueryClient({
  queryCache: new QueryCache({ onError }),
  mutationCache: new MutationCache({ onError }),
  defaultOptions: {
    queries: {
      // A signed-out answer or a refusal will not change on retry.
      retry: (failures, error) =>
        !(error instanceof ApiError && error.status >= 400 && error.status < 500) && failures < 2,
    },
  },
});
const router = createAppRouter(queryClient);

const root = document.getElementById("root");
if (!root) throw new Error("index.html has no #root element");

const app = createRoot(root);
followSession(queryClient, () => {
  app.unmount();
  queryClient.clear();
  // A view's title can name what it shows.
  document.title = "Kynes";
});
app.render(
  <StrictMode>
    <QueryClientProvider client={queryClient}>
      <RouterProvider router={router} />
    </QueryClientProvider>
  </StrictMode>,
);
