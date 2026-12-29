// The client for the HTTP interface in `docs/specifications/http-api.openapi.yml`. The interface calls no other endpoint.

export type SubjectKind = "t3-thread" | "dagu-workflow" | "dagu-run" | "other";

export interface Subject {
  kind: SubjectKind;
  id: string;
}

export interface GrantRow {
  name: string;
  value: string;
  delegable: boolean;
}

export interface OperatorChoice {
  delegable: boolean;
}

export interface TokenRequest {
  label: string;
  subject: Subject;
  "operator-choice"?: OperatorChoice | null;
  grants?: GrantRow[];
  directives?: string[];
  /** At most one of these two is given. */
  "expires-at"?: string | null;
  "lifetime-seconds"?: number | null;
}

/** A grant of a template. Its value is null where it is left blank. */
export interface TermsGrant {
  name: string;
  value: string | null;
  delegable: boolean;
}

/** The limits of a voucher made from a template, at least one of the two. */
export interface TemplateLimits {
  "valid-for-seconds": number | null;
  "max-tokens": number | null;
}

/** What a template holds. */
export interface Terms {
  label: string;
  "operator-choice": OperatorChoice | null;
  grants: TermsGrant[];
  directives: string[];
  "lifetime-seconds": number | null;
  limits: TemplateLimits | null;
}

export type TemplateScope = "personal" | "team";

export interface TemplateRevision extends Terms {
  revision: number;
  "revised-by": string;
  "revised-at": string;
  "request-id": string | null;
}

/** A template with its current revision. */
export interface Template extends TemplateRevision {
  id: string;
  scope: TemplateScope;
  name: string;
}

export type TokenState = "live" | "expired" | "revoked";
export type VoucherState = "live" | "used-up" | "expired" | "cancelled";

export interface VoucherLimits extends TemplateLimits {
  "expires-at": string | null;
}

export interface VoucherTerms extends Omit<Terms, "grants" | "limits"> {
  grants: GrantRow[];
  limits: VoucherLimits;
}

export interface VoucherEntry extends VoucherTerms {
  id: string;
  state: VoucherState;
  "created-at": string;
  "cancelled-at": string | null;
  "tokens-used": number;
  tokens: Pick<TokenEntry, "id" | "state" | "subject">[];
  "request-id"?: string | null;
  "requested-by"?: Subject | null;
}

/** Only the creation response carries the usable text. Keep it out of query and mutation caches. */
export interface CreatedVoucher {
  voucher: VoucherEntry;
  text: string;
}

/**
 * `issuing`: approved, and the signed token could not be stored yet. `interrupted`: the service stopped while it was signing the token, so
 * the request yields none.
 */
export type RequestStatus = "pending" | "issuing" | "approved" | "denied" | "interrupted";

export interface TokenEntry {
  id: string;
  label: string;
  subject: Subject;
  "operator-choice": OperatorChoice | null;
  grants: GrantRow[];
  directives: string[];
  "issued-at": string;
  "expires-at": string | null;
  "lifetime-seconds": number | null;
  "revoked-at": string | null;
  state: TokenState;
  token: string;
  "voucher-id": string | null;
}

/** What a request asks an operator to approve. */
export type RequestKind = "token" | "template" | "voucher";

export interface RequestTemplate {
  name: string;
  owner: string | null;
  revision: number;
  supplied: string[];
}

export interface ProposedToken extends Omit<TokenRequest, "grants"> {
  grants?: TermsGrant[];
  template?: RequestTemplate;
}

export type TemplateProposal = Terms & { "requested-by": Subject } & (
    | { name: string; scope: TemplateScope }
    | { revises: string; replaces: number; "source-name": string }
  );

export type TemplateDestination = { name: string; scope: TemplateScope } | { id: string; replaces: number };

export interface ProposedVoucher extends Omit<Terms, "limits"> {
  limits: Partial<VoucherLimits> | null;
  "requested-by": Subject;
  template?: RequestTemplate;
}

interface RequestRecord {
  id: string;
  status: RequestStatus;
  /** The client the request came from, or null for one stored before clients were authenticated. */
  client: string | null;
  "created-at": string;
  "decided-by": string | null;
  "decided-at": string | null;
  "token-id": string | null;
  /** The voucher that approved the request, or null when an operator decides it. */
  "presented-voucher-id": string | null;
  "voucher-id"?: string | null;
}

export interface TokenRequestEntry extends RequestRecord {
  kind: "token";
  requested: ProposedToken;
  approved: TokenRequest | null;
}

export interface TemplateRequestEntry extends RequestRecord {
  kind: "template";
  requested: TemplateProposal;
  approved: Template | null;
}

export interface VoucherRequestEntry extends RequestRecord {
  kind: "voucher";
  requested: ProposedVoucher;
  approved: VoucherTerms | null;
}

export type RequestEntry = TokenRequestEntry | TemplateRequestEntry | VoucherRequestEntry;

export interface ApprovedRequest {
  request: TokenRequestEntry;
  token: TokenEntry;
}

/** A certificate authority whose certificates name the clients. */
export interface ClientCa {
  id: string;
  label: string;
  source: "pasted" | "url";
  /** Where the public key comes from, or null when it was pasted. */
  url: string | null;
  "public-key": string;
  fingerprint: string;
  /** The only names its certificates may give a client, or null for any. */
  "allowed-principals": string[] | null;
  "last-fetched-at": string | null;
  "created-by": string;
  "created-at": string;
}

export type NewClientCa = { label: string; "allowed-principals"?: string[] } & (
  | { "public-key": string }
  | { url: string }
);

export type ClientKeyStatus = "pending" | "approved" | "revoked";

/** An individual key that enrolled. While it is pending, its label is only what its holder proposed, or null. */
export interface ClientKey {
  id: string;
  "public-key": string;
  fingerprint: string;
  status: ClientKeyStatus;
  label: string | null;
  "created-at": string;
  "approved-by": string | null;
  "approved-at": string | null;
  "revoked-by": string | null;
  "revoked-at": string | null;
}

export interface Me {
  operator: string;
  "has-keypair": boolean;
  "public-key": string | null;
}

export interface Operator {
  operator: string;
  "public-key": string;
}

/** An answer the service gave that is not a success, or a request that did not reach it. */
export class ApiError extends Error {
  readonly status: number;
  readonly code: string;
  readonly field: string | undefined;

  constructor(status: number, code: string, message: string, field?: string) {
    super(message);
    this.name = "ApiError";
    this.status = status;
    this.code = code;
    this.field = field;
  }

  /** The session has ended or never began. */
  get signedOut(): boolean {
    return this.status === 401;
  }
}

/** Status 0: the browser received no response. */
export const UNREACHABLE = 0;

/**
 * The message to show a person for an error. A fault in the service (5xx) can name server paths, so it gets a general message instead of its own.
 */
export function describeError(error: unknown): string {
  if (!(error instanceof ApiError)) return "Something went wrong in the web interface. Reload the page and try again.";
  if (error.status === UNREACHABLE) return "Kynes could not be reached. Check your connection and try again.";
  if (error.code === "custody-unavailable")
    return "Kynes cannot reach its key store right now. Try again in a minute, and if it persists, tell whoever runs Kynes.";
  if (error.code === "storage-unavailable")
    return "Kynes cannot reach its database right now. Try again in a minute, and if it persists, tell whoever runs Kynes.";
  if (error.code === "token-not-stored")
    return "The token is signed, and Kynes still cannot store it. Try again in a minute, and if it persists, tell whoever runs Kynes.";
  if (error.code === "client-ca-fetch-failed")
    return "Kynes could not fetch a public key from the URL. Check that it answers without a redirect, over HTTPS with a certificate that the service trusts, and holds one OpenSSH public key.";
  if (error.status >= 500)
    return "Kynes could not complete the request. Try again, and if it persists, tell whoever runs Kynes.";
  return error.message;
}

/** The page's operator once its session check has passed. */
let beforeChange: (signal?: AbortSignal) => Promise<string | null> = async () => null;
let operatorChanged = () => {};

export function checkBeforeEachChange(check: (signal?: AbortSignal) => Promise<string | null>, changed: () => void) {
  beforeChange = check;
  operatorChanged = changed;
}

interface RequestOptions {
  signal?: AbortSignal;
  /** Runs after the session check, immediately before the browser sends the request. */
  onSend?: () => void;
}

async function request<T>(method: string, path: string, body?: unknown, options?: RequestOptions): Promise<T> {
  const headers: Record<string, string> = { Accept: "application/json" };
  const init: RequestInit = { method, credentials: "same-origin", headers, signal: options?.signal };
  if (method !== "GET") {
    // Signing out has to work whoever is signed in.
    const operator = path.startsWith("/api/") ? await beforeChange(options?.signal) : null;
    if (operator !== null) headers["Kynes-Operator"] = operator;
    // The service accepts a changing request only with a JSON body, even when it takes no input.
    headers["Content-Type"] = "application/json";
    init.body = JSON.stringify(body ?? {});
  }
  let response: Response;
  try {
    options?.signal?.throwIfAborted();
    options?.onSend?.();
    response = await fetch(path, init);
  } catch {
    throw new ApiError(UNREACHABLE, "unreachable", "Kynes could not be reached.");
  }
  const text = await response.text().catch((error) => {
    if (response.ok) throw error;
    return "";
  });
  let parsed: unknown = null;
  try {
    parsed = text ? JSON.parse(text) : null;
  } catch {
    parsed = null;
  }
  if (!response.ok) {
    const error = (parsed ?? {}) as { code?: unknown; message?: unknown; field?: unknown };
    if (response.status === 412 && error.code === "operator-changed") operatorChanged();
    throw new ApiError(
      response.status,
      typeof error.code === "string" ? error.code : "unexpected",
      typeof error.message === "string" ? error.message : `Kynes answered ${response.status}.`,
      typeof error.field === "string" ? error.field : undefined,
    );
  }
  return parsed as T;
}

export const api = {
  me: () => request<Me>("GET", "/api/me"),
  checkSession: (signal: AbortSignal) => request<Me>("GET", "/api/me", undefined, { signal }),
  createKeypair: () => request<Operator>("POST", "/api/key"),
  tokens: (state: "live" | "all") =>
    request<{ tokens: TokenEntry[] }>("GET", `/api/tokens?state=${state}`).then((answer) => answer.tokens),
  token: (id: string) => request<TokenEntry>("GET", `/api/tokens/${encodeURIComponent(id)}`),
  preview: (body: TokenRequest) =>
    request<{ datalog: string; "lifetime-seconds": number | null }>("POST", "/api/tokens/preview", body),
  createToken: (body: TokenRequest) => request<TokenEntry>("POST", "/api/tokens", body),
  revoke: (id: string) => request<TokenEntry>("POST", `/api/tokens/${encodeURIComponent(id)}/revoke`),
  requests: (state: "pending" | "all") =>
    request<{ requests: RequestEntry[] }>("GET", `/api/requests?state=${state}`).then((answer) => answer.requests),
  request: (id: string) => request<RequestEntry>("GET", `/api/requests/${encodeURIComponent(id)}`),
  approveRequest: (id: string, body: TokenRequest) =>
    request<ApprovedRequest>("POST", `/api/requests/${encodeURIComponent(id)}/approve`, body),
  approveTemplateRequest: (id: string, body: Terms & TemplateDestination) =>
    request<{ request: TemplateRequestEntry; template: Template }>(
      "POST",
      `/api/requests/${encodeURIComponent(id)}/approve`,
      body,
    ),
  approveVoucherRequest: (id: string, body: VoucherTerms) =>
    request<{ request: VoucherRequestEntry; voucher: VoucherEntry }>(
      "POST",
      `/api/requests/${encodeURIComponent(id)}/approve`,
      body,
    ),
  denyRequest: (id: string) => request<RequestEntry>("POST", `/api/requests/${encodeURIComponent(id)}/deny`),
  templates: () => request<{ templates: Template[] }>("GET", "/api/templates").then((answer) => answer.templates),
  template: (id: string) => request<Template>("GET", `/api/templates/${encodeURIComponent(id)}`),
  createTemplate: (scope: TemplateScope, name: string, terms: Terms) =>
    request<Template>("POST", "/api/templates", { scope, name, ...terms }),
  deleteTemplate: (id: string) => request<null>("DELETE", `/api/templates/${encodeURIComponent(id)}`),
  templateRevisions: (id: string) =>
    request<{ revisions: TemplateRevision[] }>("GET", `/api/templates/${encodeURIComponent(id)}/revisions`).then(
      (answer) => answer.revisions,
    ),
  reviseTemplate: (id: string, replaces: number, terms: Terms) =>
    request<Template>("POST", `/api/templates/${encodeURIComponent(id)}/revisions`, { replaces, ...terms }),
  vouchers: (state: "live" | "all") =>
    request<{ vouchers: VoucherEntry[] }>("GET", `/api/vouchers?state=${state}`).then((answer) => answer.vouchers),
  voucher: (id: string, signal?: AbortSignal) =>
    request<VoucherEntry>("GET", `/api/vouchers/${encodeURIComponent(id)}`, undefined, { signal }),
  previewVoucher: (body: VoucherTerms) => request<{ datalog: string }>("POST", "/api/vouchers/preview", body),
  createVoucher: (body: VoucherTerms, options: RequestOptions) =>
    request<CreatedVoucher>("POST", "/api/vouchers", body, options),
  cancelVoucher: (id: string, revokeTokens: boolean, options: RequestOptions) =>
    request<VoucherEntry>(
      "POST",
      `/api/vouchers/${encodeURIComponent(id)}/cancel`,
      { "revoke-tokens": revokeTokens },
      options,
    ),
  clientCas: () =>
    request<{ "client-cas": ClientCa[] }>("GET", "/api/client-cas").then((answer) => answer["client-cas"]),
  addClientCa: (body: NewClientCa) => request<ClientCa>("POST", "/api/client-cas", body),
  refreshClientCa: (id: string) => request<ClientCa>("POST", `/api/client-cas/${encodeURIComponent(id)}/refresh`),
  removeClientCa: (id: string) => request<null>("DELETE", `/api/client-cas/${encodeURIComponent(id)}`),
  clientKeys: () =>
    request<{ "client-keys": ClientKey[] }>("GET", "/api/client-keys").then((answer) => answer["client-keys"]),
  approveClientKey: (id: string, label: string) =>
    request<ClientKey>("POST", `/api/client-keys/${encodeURIComponent(id)}/approve`, { label }),
  rejectClientKey: (id: string) => request<null>("POST", `/api/client-keys/${encodeURIComponent(id)}/reject`),
  revokeClientKey: (id: string) => request<ClientKey>("POST", `/api/client-keys/${encodeURIComponent(id)}/revoke`),
  grantNames: () => request<{ names: string[] }>("GET", "/api/grant-names").then((answer) => answer.names),
  setGrantNames: (names: string[]) =>
    request<{ names: string[] }>("PUT", "/api/grant-names", { names }).then((answer) => answer.names),
};

/** Ends the session through the sign-in endpoints. */
export const signOutRequest = () => request<null>("POST", "/auth/logout");
