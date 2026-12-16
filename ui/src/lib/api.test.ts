import { describe, expect, it } from "vitest";
import { ApiError, describeError, UNREACHABLE } from "@/lib/api";
import { refusalText } from "@/lib/sign-in";

describe("describeError", () => {
  it("shows the service's own message for a refusal", () => {
    expect(describeError(new ApiError(409, "no-keypair", "Create your keypair first."))).toBe(
      "Create your keypair first.",
    );
  });

  it("hides the message of a fault, which can name server paths", () => {
    const message = describeError(new ApiError(503, "storage-unavailable", "/var/lib/kynes/kynes.db: disk I/O error"));
    expect(message).not.toContain("/var/lib");
    expect(describeError(new ApiError(500, "internal", "panic at src/server/api.rs:12"))).not.toContain("src/");
  });

  it("says when the service could not be reached", () => {
    expect(describeError(new ApiError(UNREACHABLE, "unreachable", ""))).toMatch(/could not be reached/);
  });
});

describe("refusalText", () => {
  it("explains each reason the service gives, and treats any other as a failure", () => {
    expect(refusalText("missing-claim").title).toMatch(/no operator claim/);
    expect(refusalText("invalid-handle").title).toMatch(/not a handle/);
    expect(refusalText("something-new")).toEqual(refusalText("failed"));
  });
});
