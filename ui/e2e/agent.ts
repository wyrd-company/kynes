import { createHash, randomBytes } from "node:crypto";
import type { APIRequestContext } from "@playwright/test";

/** The one client of the development service, `examples/dev-service.rs`. */
export const CLIENT = "development";
const SECRET = "the-development-client-secret-not-a-secret";

/** Submits a request for the token `data` describes, as `kynes request` does from that client. */
export function submitRequest(request: APIRequestContext, baseURL: string, data: object) {
  return request.post(`${baseURL}/api/agent/requests`, {
    headers: { Authorization: `Basic ${Buffer.from(`${CLIENT}:${SECRET}`).toString("base64")}` },
    data: { kind: "token", "pickup-hash": createHash("sha256").update(randomBytes(32)).digest("hex"), ...data },
  });
}
