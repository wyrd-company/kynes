import { describe, expect, test } from "vitest";
import { draftContent } from "./request-draft";
import { emptyTemplateForm } from "./template-form";
import { emptyDirective, emptyForm, emptyGrant } from "./token-form";
import { voucherForm } from "./voucher-form";

describe("what was written on a request", () => {
  test("compares the active fields, not an inactive date, preset, row key or operator choice", () => {
    const token = emptyForm();
    const voucher = voucherForm();
    const grant = { ...emptyGrant(), name: "merge", value: "example/release" };
    const directive = { ...emptyDirective(), text: "Wait for approval" };
    const base = { ...token, rows: [grant, directive] };

    expect(
      draftContent({
        ...base,
        date: "2027-01-01T08:00",
        otherDuration: 7_201,
        choiceDelegable: !base.choiceDelegable,
        rows: [{ ...grant, key: "new-grant" }, emptyGrant(), { ...directive, key: "new-directive" }],
      }),
    ).toBe(draftContent(base));
    expect(draftContent({ ...voucher, date: "2027-01-01T08:00", otherValidFor: 7_201 })).toBe(draftContent(voucher));
    expect(draftContent({ ...voucher, validFor: "date", date: "2027-01-01T08:00" })).not.toBe(
      draftContent({ ...voucher, validFor: "date", date: "2027-01-02T08:00" }),
    );
  });

  test("compares what can be saved, including partial rows and a new template's destination", () => {
    const form = emptyTemplateForm();
    const template = { ...form, name: "release", label: "Release" };
    expect(draftContent({ ...template, name: "another" }, "new")).not.toBe(draftContent(template, "new"));
    expect(draftContent({ ...template, scope: "team" }, "new")).not.toBe(draftContent(template, "new"));
    expect(draftContent(template, "a")).not.toBe(draftContent(template, "b"));
    expect(
      draftContent({
        ...template,
        rows: [{ ...emptyGrant(), type: "grant", name: "", value: "half written", delegable: false }],
      }),
    ).not.toBe(draftContent(template));
  });
});
