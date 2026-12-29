import type { QueryClient } from "@tanstack/react-query";
import {
  createRootRouteWithContext,
  createRoute,
  createRouter,
  Link,
  Outlet,
  redirect,
  useLocation,
} from "@tanstack/react-router";
import { CircleAlertIcon, RotateCwIcon } from "lucide-react";
import { AppLayout } from "@/components/layout";
import { Alert, AlertDescription, AlertTitle } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { Toaster } from "@/components/ui/sonner";
import { ApiError, describeError } from "@/lib/api";
import { meQuery } from "@/lib/queries";
import { readRefusal } from "@/lib/sign-in";
import { AddCaView } from "@/routes/add-ca";
import { ClientsView } from "@/routes/clients";
import { EditTemplateView } from "@/routes/edit-template";
import { KeyView } from "@/routes/key";
import { NewTemplateView } from "@/routes/new-template";
import { NewTokenView } from "@/routes/new-token";
import { NewVoucherView } from "@/routes/new-voucher";
import { RequestDetailView } from "@/routes/request-detail";
import { RequestsView } from "@/routes/requests";
import { SettingsView } from "@/routes/settings";
import { SignIn } from "@/routes/sign-in";
import { TemplateDetailView } from "@/routes/template-detail";
import { TemplatesView } from "@/routes/templates";
import { TokensView } from "@/routes/tokens";
import { VoucherDetailView } from "@/routes/voucher-detail";
import { VouchersView } from "@/routes/vouchers";

const rootRoute = createRootRouteWithContext<{ queryClient: QueryClient }>()({
  component: () => (
    <>
      <Outlet />
      <Toaster />
    </>
  ),
  notFoundComponent: () => (
    <div className="mx-auto max-w-prose px-4 py-16">
      <h1 className="text-2xl font-semibold">There is no page here</h1>
      <p className="text-muted-foreground mt-2">
        <Link to="/tokens" className="text-primary underline underline-offset-4">
          Go to your tokens
        </Link>
      </p>
    </div>
  ),
});

const signInRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: "/sign-in",
  component: function SignInRoute() {
    // Read from the query string itself: the router's own parsing reads JSON, so `claim=123` would become a number.
    const searchStr = useLocation({ select: (location) => location.searchStr });
    const { refused, claim } = readRefusal(searchStr);
    return <SignIn refused={refused} claim={claim} />;
  },
});

/** The parameter `name` of a query, when it is there. The router reads JSON, so an id of digits that someone typed by hand is a number by now. */
function textIn<Name extends string>(search: Record<string, unknown>, name: Name): { [name in Name]?: string } {
  const value = search[name];
  return value === undefined || value === "" ? {} : ({ [name]: String(value) } as { [name in Name]: string });
}

/** Every view of a signed-in operator. Without a session the browser goes to sign in. */
const appRoute = createRoute({
  getParentRoute: () => rootRoute,
  id: "app",
  beforeLoad: async ({ context }) => {
    try {
      await context.queryClient.ensureQueryData(meQuery);
    } catch (error) {
      if (error instanceof ApiError && error.signedOut) throw redirect({ to: "/sign-in" });
      throw error;
    }
  },
  component: AppLayout,
  errorComponent: ({ error, reset }) => (
    <main id="main" className="mx-auto max-w-prose px-4 py-16">
      <Alert variant="destructive">
        <CircleAlertIcon aria-hidden />
        <AlertTitle>Kynes could not load this page</AlertTitle>
        <AlertDescription>
          <p>{describeError(error)}</p>
          <Button variant="outline" size="sm" className="mt-2" onClick={reset}>
            <RotateCwIcon aria-hidden />
            Try again
          </Button>
        </AlertDescription>
      </Alert>
    </main>
  ),
});

const indexRoute = createRoute({
  getParentRoute: () => appRoute,
  path: "/",
  beforeLoad: () => {
    throw redirect({ to: "/tokens" });
  },
});

const tokensRoute = createRoute({
  getParentRoute: () => appRoute,
  path: "/tokens",
  validateSearch: (search: Record<string, unknown>): { all?: boolean } =>
    search.all === true || search.all === "true" ? { all: true } : {},
  component: function TokensRoute() {
    const { all } = tokensRoute.useSearch();
    const navigate = tokensRoute.useNavigate();
    return (
      <TokensView
        all={all ?? false}
        setAll={(next) => navigate({ search: next ? { all: true } : {}, replace: true })}
      />
    );
  },
});

const requestsRoute = createRoute({
  getParentRoute: () => appRoute,
  path: "/requests",
  validateSearch: (search: Record<string, unknown>): { all?: boolean } =>
    search.all === true || search.all === "true" ? { all: true } : {},
  component: function RequestsRoute() {
    const { all } = requestsRoute.useSearch();
    const navigate = requestsRoute.useNavigate();
    return (
      <RequestsView
        all={all ?? false}
        setAll={(next) => navigate({ search: next ? { all: true } : {}, replace: true })}
      />
    );
  },
});

const requestDetailRoute = createRoute({
  getParentRoute: () => appRoute,
  path: "/requests/$id",
  component: function RequestDetailRoute() {
    const { id } = requestDetailRoute.useParams();
    return <RequestDetailView key={id} id={id} />;
  },
});

const newTokenRoute = createRoute({
  getParentRoute: () => appRoute,
  path: "/tokens/new",
  validateSearch: (search: Record<string, unknown>): { template?: string } => textIn(search, "template"),
  component: function NewTokenRoute() {
    const { template } = newTokenRoute.useSearch();
    return <NewTokenView key={template ?? ""} template={template} />;
  },
});

const vouchersRoute = createRoute({
  getParentRoute: () => appRoute,
  path: "/vouchers",
  validateSearch: (search: Record<string, unknown>): { all?: boolean } =>
    search.all === true || search.all === "true" ? { all: true } : {},
  component: function VouchersRoute() {
    const { all } = vouchersRoute.useSearch();
    const navigate = vouchersRoute.useNavigate();
    return (
      <VouchersView
        all={all ?? false}
        setAll={(next) => navigate({ search: next ? { all: true } : {}, replace: true })}
      />
    );
  },
});

const newVoucherRoute = createRoute({
  getParentRoute: () => appRoute,
  path: "/vouchers/new",
  validateSearch: (search: Record<string, unknown>): { template?: string } => textIn(search, "template"),
  component: function NewVoucherRoute() {
    const { template } = newVoucherRoute.useSearch();
    return <NewVoucherView key={template ?? ""} template={template} />;
  },
});

const voucherDetailRoute = createRoute({
  getParentRoute: () => appRoute,
  path: "/vouchers/$id",
  component: function VoucherDetailRoute() {
    const { id } = voucherDetailRoute.useParams();
    return <VoucherDetailView key={id} id={id} />;
  },
});

const templatesRoute = createRoute({ getParentRoute: () => appRoute, path: "/templates", component: TemplatesView });

const newTemplateRoute = createRoute({
  getParentRoute: () => appRoute,
  path: "/templates/new",
  validateSearch: (search: Record<string, unknown>): { token?: string; voucher?: string } =>
    textIn(search, "voucher").voucher ? textIn(search, "voucher") : textIn(search, "token"),
  component: function NewTemplateRoute() {
    const { token, voucher } = newTemplateRoute.useSearch();
    return <NewTemplateView key={voucher ?? token ?? ""} token={token} voucher={voucher} />;
  },
});

const templateDetailRoute = createRoute({
  getParentRoute: () => appRoute,
  path: "/templates/$id",
  component: function TemplateDetailRoute() {
    const { id } = templateDetailRoute.useParams();
    return <TemplateDetailView key={id} id={id} />;
  },
});

const editTemplateRoute = createRoute({
  getParentRoute: () => appRoute,
  path: "/templates/$id/edit",
  validateSearch: (search: Record<string, unknown>): { from?: number } =>
    Number.isSafeInteger(search.from) ? { from: Number(search.from) } : {},
  component: function EditTemplateRoute() {
    const { id } = editTemplateRoute.useParams();
    const { from } = editTemplateRoute.useSearch();
    return <EditTemplateView key={`${id} ${from}`} id={id} from={from} />;
  },
});

const clientsRoute = createRoute({ getParentRoute: () => appRoute, path: "/clients", component: ClientsView });
const addCaRoute = createRoute({ getParentRoute: () => appRoute, path: "/clients/add-ca", component: AddCaView });

const keyRoute = createRoute({ getParentRoute: () => appRoute, path: "/key", component: KeyView });
const settingsRoute = createRoute({ getParentRoute: () => appRoute, path: "/settings", component: SettingsView });

const routeTree = rootRoute.addChildren([
  signInRoute,
  appRoute.addChildren([
    indexRoute,
    tokensRoute,
    requestsRoute,
    requestDetailRoute,
    newTokenRoute,
    vouchersRoute,
    newVoucherRoute,
    voucherDetailRoute,
    templatesRoute,
    newTemplateRoute,
    templateDetailRoute,
    editTemplateRoute,
    clientsRoute,
    addCaRoute,
    keyRoute,
    settingsRoute,
  ]),
]);

export function createAppRouter(queryClient: QueryClient) {
  return createRouter({ routeTree, context: { queryClient }, defaultPreload: false });
}

declare module "@tanstack/react-router" {
  interface Register {
    router: ReturnType<typeof createAppRouter>;
  }
}
