import { describe, expect, it } from "vitest";
import {
  emptyDirective,
  emptyForm,
  errorKeyFor,
  formFromRequest,
  localErrors,
  type Row,
  rowField,
  sentence,
  subjectFromInput,
  type TokenForm,
  toRequest,
} from "@/lib/token-form";

const now = new Date("2026-12-16T08:00:00Z");

function grant(name: string, value: string, delegable: boolean): Row {
  return { key: `g-${name}-${value}`, type: "grant", name, value, delegable };
}

/** The issue's acceptance scenario. */
function releaseNight(): TokenForm {
  return {
    ...emptyForm(),
    label: "Kynes release night",
    kind: "t3-thread",
    id: "thread-1",
    choice: true,
    choiceDelegable: true,
    rows: [
      grant("merge", "wyrd-company/kynes", true),
      { key: "blank", type: "grant", name: "", value: "", delegable: true },
      grant("release", "wyrd-company/kynes", false),
      { ...emptyDirective(), key: "d1", text: "Do not merge until CI is green" } as Row,
    ],
  };
}

describe("toRequest", () => {
  it("builds the acceptance scenario's request and leaves out a blank row", () => {
    expect(toRequest(releaseNight(), now)).toEqual({
      label: "Kynes release night",
      subject: { kind: "t3-thread", id: "thread-1" },
      "operator-choice": { delegable: true },
      grants: [
        { name: "merge", value: "wyrd-company/kynes", delegable: true },
        { name: "release", value: "wyrd-company/kynes", delegable: false },
      ],
      directives: ["Do not merge until CI is green"],
      "expires-at": "2026-12-17T08:00:00Z",
    });
  });

  it("leaves the operator choice and the expiry out when they are not chosen", () => {
    const request = toRequest({ ...releaseNight(), choice: false, ttl: "none" }, now);
    expect(request["operator-choice"]).toBeNull();
    expect(request["expires-at"]).toBeNull();
  });
});

describe("localErrors", () => {
  it("finds nothing wrong with the acceptance scenario", () => {
    expect(localErrors(releaseNight(), now)).toEqual({});
  });

  it("asks for a label, a subject id, and both halves of a grant", () => {
    const form = { ...emptyForm(), rows: [grant("merge", "", false), grant("", "x", false)] };
    const errors = localErrors(form, now);
    expect(Object.keys(errors).sort()).toEqual(
      ["label", "subject.id", rowField("g-merge-", "value"), rowField("g--x", "name")].sort(),
    );
  });

  it("checks a Dagu run id and a chosen date", () => {
    const form = {
      ...releaseNight(),
      kind: "dagu-run" as const,
      id: "no-slash",
      ttl: "date" as const,
      date: "2020-01-01T00:00",
    };
    expect(Object.keys(localErrors(form, now)).sort()).toEqual(["expires-at", "subject.id"]);
  });
});

describe("errorKeyFor", () => {
  it("finds the row a grant or directive index names, counting only rows sent", () => {
    const form = releaseNight();
    expect(errorKeyFor("grants[1].name", form)).toBe(rowField("g-release-wyrd-company/kynes", "name"));
    expect(errorKeyFor("grants[1].value", form)).toBe(rowField("g-release-wyrd-company/kynes", "value"));
    expect(errorKeyFor("grants[0]", form)).toBe(rowField("g-merge-wyrd-company/kynes", "name"));
    expect(errorKeyFor("directives[0]", form)).toBe(rowField("d1", "text"));
  });

  it("maps the other fields, and anything else to the form", () => {
    const form = releaseNight();
    expect(errorKeyFor("label", form)).toBe("label");
    expect(errorKeyFor("subject.id", form)).toBe("subject.id");
    expect(errorKeyFor("subject", form)).toBe("subject.id");
    expect(errorKeyFor("expires-at", form)).toBe("expires-at");
    expect(errorKeyFor("operator-choice.delegable", form)).toBe("operator-choice");
    expect(errorKeyFor("grants[9].name", form)).toBe("form");
    expect(errorKeyFor(undefined, form)).toBe("form");
  });
});

describe("sentence", () => {
  it("capitalizes and ends the service's reason", () => {
    expect(sentence("the same grant is given twice")).toBe("The same grant is given twice.");
    expect(sentence("Already a sentence.")).toBe("Already a sentence.");
  });
});

describe("subjectFromInput", () => {
  it("sets the kind from a known kind pasted in front of the id, as `kynes whoami` prints it", () => {
    expect(subjectFromInput("other", "t3-thread:abc-123")).toEqual({ kind: "t3-thread", id: "abc-123" });
    expect(subjectFromInput("t3-thread", "dagu-workflow:nightly")).toEqual({ kind: "dagu-workflow", id: "nightly" });
    expect(subjectFromInput("t3-thread", "dagu-run:nightly/run-1")).toEqual({ kind: "dagu-run", id: "nightly/run-1" });
    expect(subjectFromInput("t3-thread", "other:somebody")).toEqual({ kind: "other", id: "somebody" });
  });

  it("takes off only the one leading kind, so the colons in a T3 Code thread id stay", () => {
    expect(subjectFromInput("other", "t3-thread:thread:delegated-task:command%3Amcp")).toEqual({
      kind: "t3-thread",
      id: "thread:delegated-task:command%3Amcp",
    });
    expect(subjectFromInput("t3-thread", "t3-thread:t3-thread:x")).toEqual({ kind: "t3-thread", id: "t3-thread:x" });
  });

  it("leaves an id with no known kind in front as typed, whatever the chosen kind", () => {
    expect(subjectFromInput("dagu-workflow", "nightly")).toEqual({ kind: "dagu-workflow", id: "nightly" });
    expect(subjectFromInput("t3-thread", "thread:delegated-task:x")).toEqual({
      kind: "t3-thread",
      id: "thread:delegated-task:x",
    });
    expect(subjectFromInput("other", "t3-thread")).toEqual({ kind: "other", id: "t3-thread" });
    expect(subjectFromInput("other", "")).toEqual({ kind: "other", id: "" });
  });

  it("drops the space a paste carries around the identity", () => {
    expect(subjectFromInput("other", "  t3-thread:abc \n")).toEqual({ kind: "t3-thread", id: "abc" });
  });
});

describe("formFromRequest", () => {
  it("prefills every field from a submitted token request including expiry", () => {
    const form = formFromRequest({
      label: "Requested release",
      subject: { kind: "t3-thread", id: "agent-1" },
      "operator-choice": { delegable: true },
      grants: [{ name: "merge", value: "wyrd-company/kynes", delegable: true }],
      directives: ["Wait for CI"],
      "expires-at": "2026-12-25T12:00:00Z",
    });
    expect(form.label).toBe("Requested release");
    expect(form.kind).toBe("t3-thread");
    expect(form.id).toBe("agent-1");
    expect(form.choice).toBe(true);
    expect(form.choiceDelegable).toBe(true);
    expect(form.rows).toHaveLength(2);
    expect(form.ttl).toBe("date");
    expect(form.date).toMatch(/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}$/);
  });

  it("maps an absent expiry to no expiry", () => {
    const form = formFromRequest({
      label: "No expiry request",
      subject: { kind: "other", id: "worker" },
      "operator-choice": null,
      grants: [],
      directives: [],
      "expires-at": null,
    });
    expect(form.ttl).toBe("none");
    expect(form.date).toBe("");
    expect(form.choice).toBe(false);
    expect(form.exactExpiresAt).toBeUndefined();
  });

  it("preserves exact seconds and DST-ambiguous instants until the operator edits the expiry", () => {
    const dstFallBack = "2031-11-02T09:30:47Z";
    const form = formFromRequest({
      label: "DST round-trip",
      subject: { kind: "t3-thread", id: "agent-1" },
      "operator-choice": null,
      grants: [],
      directives: [],
      "expires-at": dstFallBack,
    });
    expect(form.exactExpiresAt).toBe(dstFallBack);
    expect(localErrors(form, now)).toEqual({});
    expect(toRequest(form, now)["expires-at"]).toBe(dstFallBack);

    const ordinary = "2027-06-15T14:22:53Z";
    const ordinaryForm = formFromRequest({
      label: "Seconds round-trip",
      subject: { kind: "t3-thread", id: "agent-2" },
      "operator-choice": null,
      grants: [],
      directives: [],
      "expires-at": ordinary,
    });
    expect(toRequest(ordinaryForm, now)["expires-at"]).toBe(ordinary);

    const edited = { ...form, ttl: "24h" as const, exactExpiresAt: undefined };
    expect(toRequest(edited, now)["expires-at"]).toBe("2026-12-17T08:00:00Z");
  });
});
