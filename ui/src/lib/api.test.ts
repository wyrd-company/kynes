import { afterEach, describe, expect, it, vi } from "vitest";
import { ApiError, api, checkBeforeEachChange, describeError, UNREACHABLE } from "@/lib/api";
import { readRefusal, refusalText } from "@/lib/sign-in";

describe("describeError", () => {
  it("shows the service's own message for a refusal", () => {
    expect(describeError(new ApiError(409, "no-keypair", "Create your keypair first."))).toBe(
      "Create your keypair first.",
    );
  });

  it("hides the message of a fault, which can name server paths", () => {
    const message = describeError(new ApiError(503, "storage-unavailable", "/var/lib/kynes/kynes.db: disk I/O error"));
    expect(message).not.toContain("/var/lib");
    expect(message).toMatch(/^Kynes cannot reach its database/);
    expect(describeError(new ApiError(500, "internal", "panic at src/server/api.rs:12"))).not.toContain("src/");
  });

  it("says that a token which could not be stored is signed", () => {
    expect(describeError(new ApiError(503, "token-not-stored", "disk full"))).toMatch(/^The token is signed/);
  });

  it("says what to check when a CA's key could not be fetched", () => {
    expect(describeError(new ApiError(502, "client-ca-fetch-failed", "connect 10.0.0.1"))).toMatch(
      /^Kynes could not fetch a public key from the URL\. Check /,
    );
  });

  it("says when the service could not be reached", () => {
    expect(describeError(new ApiError(UNREACHABLE, "unreachable", ""))).toMatch(/could not be reached/);
  });
});

describe("the calls about clients", () => {
  const answers = (status: number, body: unknown) => {
    const fetched = vi.fn(async () => new Response(body === null ? null : JSON.stringify(body), { status }));
    vi.stubGlobal("fetch", fetched);
    return fetched;
  };
  afterEach(() => {
    vi.unstubAllGlobals();
    checkBeforeEachChange(
      async () => null,
      () => {},
    );
  });

  it("take the lists out of the objects that wrap them", async () => {
    answers(200, { "client-cas": [{ id: "a" }] });
    expect(await api.clientCas()).toEqual([{ id: "a" }]);
    answers(200, { "client-keys": [{ id: "b" }] });
    expect(await api.clientKeys()).toEqual([{ id: "b" }]);
  });

  it("send an empty object and the page's operator with each action that takes no input, removal included", async () => {
    checkBeforeEachChange(
      async () => "erin",
      () => {},
    );
    const fetched = answers(204, null);
    await api.removeClientCa("a");
    await api.refreshClientCa("a");
    await api.rejectClientKey("b");
    await api.revokeClientKey("b");
    const headers = expect.objectContaining({ "Kynes-Operator": "erin", "Content-Type": "application/json" });
    expect(fetched.mock.calls).toEqual(
      [
        ["/api/client-cas/a", "DELETE"],
        ["/api/client-cas/a/refresh", "POST"],
        ["/api/client-keys/b/reject", "POST"],
        ["/api/client-keys/b/revoke", "POST"],
      ].map(([path, method]) => [path, expect.objectContaining({ method, headers, body: "{}" })]),
    );
  });

  it("leave the page when the service says that the operator changed", async () => {
    const changed = vi.fn();
    checkBeforeEachChange(async () => "erin", changed);
    answers(412, { code: "operator-changed", message: "Another operator is signed in." });
    await expect(api.approveClientKey("b", "build-box")).rejects.toMatchObject({ status: 412 });
    expect(changed).toHaveBeenCalledOnce();
  });
});

describe("refusalText", () => {
  it("explains each reason the service gives, and treats any other as a failure", () => {
    expect(refusalText("missing-claim").title).toBe("Your account has no {claim} claim");
    expect(refusalText("invalid-handle").title).toMatch(/not a handle/);
    expect(refusalText("something-new")).toEqual(refusalText("failed"));
  });
});

describe("readRefusal", () => {
  it("reads the reason and the claim as the plain text of the link", () => {
    expect(readRefusal("?refused=missing-claim&claim=kynes_operator")).toEqual({
      refused: "missing-claim",
      claim: "kynes_operator",
    });
    // Values that look like JSON stay text: a claim named 123 is not a number.
    expect(readRefusal("?refused=invalid-handle&claim=123")).toEqual({ refused: "invalid-handle", claim: "123" });
    expect(readRefusal("?claim=%22a%22")).toEqual({ refused: undefined, claim: '"a"' });
    expect(readRefusal("")).toEqual({ refused: undefined, claim: undefined });
  });
});
