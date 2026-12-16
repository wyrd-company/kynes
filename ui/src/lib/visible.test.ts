import { describe, expect, it } from "vitest";
import { hasHidden, segments } from "@/lib/visible";

describe("segments", () => {
  it("leaves plain text as one run", () => {
    expect(segments("merge wyrd-company/kynes")).toEqual([{ at: 0, text: "merge wyrd-company/kynes" }]);
  });

  it("marks a carriage return, a right-to-left override and a zero-width space by code point", () => {
    expect(segments("a\rb\u202Ec\u200B")).toEqual([
      { at: 0, text: "a" },
      { at: 1, mark: "U+000D", name: "carriage return" },
      { at: 2, text: "b" },
      { at: 3, mark: "U+202E", name: "right-to-left override" },
      { at: 4, text: "c" },
      { at: 5, mark: "U+200B", name: "zero-width space" },
    ]);
  });

  it("marks every space but the plain one", () => {
    expect(segments("a b\u00A0c").map((part) => ("mark" in part ? part.mark : part.text))).toEqual([
      "a b",
      "U+00A0",
      "c",
    ]);
  });

  it("keeps the characters it is told to keep", () => {
    expect(segments("one\ntwo", "\n")).toEqual([{ at: 0, text: "one\ntwo" }]);
    expect(hasHidden("one\ntwo")).toBe(true);
    expect(hasHidden("one\ntwo", "\n")).toBe(false);
  });

  it("names a hidden character it has no name for", () => {
    expect(segments("\u{E000}")).toEqual([{ at: 0, mark: "U+E000", name: "invisible character" }]);
  });

  it("counts offsets in UTF-16 units past characters outside the basic plane", () => {
    expect(segments("😀\u200E")).toEqual([
      { at: 0, text: "😀" },
      { at: 2, mark: "U+200E", name: "left-to-right mark" },
    ]);
  });
});
