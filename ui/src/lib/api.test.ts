import { describe, expect, it } from "vitest";
import { ApiError, describeError, UNREACHABLE } from "@/lib/api";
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

  it("says when the service could not be reached", () => {
    expect(describeError(new ApiError(UNREACHABLE, "unreachable", ""))).toMatch(/could not be reached/);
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
