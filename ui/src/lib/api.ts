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
  "expires-at"?: string | null;
}

export type TokenState = "live" | "expired" | "revoked";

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
  "revoked-at": string | null;
  state: TokenState;
  token: string;
}

/** What a request asks an operator to approve. */
export type RequestKind = "token";

export interface RequestEntry {
  id: string;
  kind: RequestKind;
  status: RequestStatus;
  /** The client the request came from, or null for one stored before clients had credentials. */
  client: string | null;
  "created-at": string;
  "decided-by": string | null;
  "decided-at": string | null;
  "token-id": string | null;
  requested: TokenRequest;
  approved: TokenRequest | null;
}

export interface ApprovedRequest {
  request: RequestEntry;
  token: TokenEntry;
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

/** Status 0: the request did not reach the service. */
export const UNREACHABLE = 0;

/**
 * The message to show a person for an error. A fault in the service (5xx) can name server paths, so it gets a general message instead of its own.
 */
export function describeError(error: unknown): string {
  if (!(error instanceof ApiError)) return "Something went wrong in the web interface. Reload the page and try again.";
  if (error.status === UNREACHABLE) return "Kynes could not be reached. Check your connection and try again.";
  if (error.code === "custody-unavailable")
    return "Kynes cannot reach its key store right now. Try again in a minute, and if it persists, tell whoever runs Kynes.";
  if (error.code === "token-not-stored")
    return "The token is signed, and Kynes still cannot store it. Try again in a minute, and if it persists, tell whoever runs Kynes.";
  if (error.status >= 500)
    return "Kynes could not complete the request. Try again, and if it persists, tell whoever runs Kynes.";
  return error.message;
}

async function request<T>(method: string, path: string, body?: unknown): Promise<T> {
  const init: RequestInit = { method, credentials: "same-origin", headers: { Accept: "application/json" } };
  if (method !== "GET") {
    // The service accepts a changing request only with a JSON body, even when it takes no input.
    init.headers = { ...init.headers, "Content-Type": "application/json" };
    init.body = JSON.stringify(body ?? {});
  }
  let response: Response;
  try {
    response = await fetch(path, init);
  } catch {
    throw new ApiError(UNREACHABLE, "unreachable", "Kynes could not be reached.");
  }
  const text = await response.text();
  let parsed: unknown = null;
  try {
    parsed = text ? JSON.parse(text) : null;
  } catch {
    parsed = null;
  }
  if (!response.ok) {
    const error = (parsed ?? {}) as { code?: unknown; message?: unknown; field?: unknown };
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
  createKeypair: () => request<Operator>("POST", "/api/key"),
  tokens: (state: "live" | "all") =>
    request<{ tokens: TokenEntry[] }>("GET", `/api/tokens?state=${state}`).then((answer) => answer.tokens),
  token: (id: string) => request<TokenEntry>("GET", `/api/tokens/${encodeURIComponent(id)}`),
  preview: (body: TokenRequest) =>
    request<{ datalog: string }>("POST", "/api/tokens/preview", body).then((answer) => answer.datalog),
  createToken: (body: TokenRequest) => request<TokenEntry>("POST", "/api/tokens", body),
  revoke: (id: string) => request<TokenEntry>("POST", `/api/tokens/${encodeURIComponent(id)}/revoke`),
  requests: (state: "pending" | "all") =>
    request<{ requests: RequestEntry[] }>("GET", `/api/requests?state=${state}`).then((answer) => answer.requests),
  request: (id: string) => request<RequestEntry>("GET", `/api/requests/${encodeURIComponent(id)}`),
  approveRequest: (id: string, body: TokenRequest) =>
    request<ApprovedRequest>("POST", `/api/requests/${encodeURIComponent(id)}/approve`, body),
  denyRequest: (id: string) => request<RequestEntry>("POST", `/api/requests/${encodeURIComponent(id)}/deny`),
  grantNames: () => request<{ names: string[] }>("GET", "/api/grant-names").then((answer) => answer.names),
  setGrantNames: (names: string[]) =>
    request<{ names: string[] }>("PUT", "/api/grant-names", { names }).then((answer) => answer.names),
};

/** Ends the session through the sign-in endpoints. */
export const signOutRequest = () => request<null>("POST", "/auth/logout");
