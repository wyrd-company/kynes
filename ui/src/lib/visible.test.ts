import { describe, expect, it } from "vitest";
import { canLookAlike, codePoint, hasHidden, lookAlikes, segments } from "@/lib/visible";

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

  /** The text with each mark in brackets, and the character it is about before it when that shows. */
  const written = (...args: Parameters<typeof segments>) =>
    segments(...args)
      .map((part) => ("mark" in part ? `${part.shown ?? ""}[${part.mark}]` : part.text))
      .join("");

  it("marks a plain space where it cannot be seen or counted, and leaves one between words", () => {
    expect(written("example/repo ")).toBe("example/repo[U+0020]");
    expect(written(" a b ")).toBe("[U+0020]a b[U+0020]");
    expect(written("a  b   c")).toBe("a[U+0020 ×2]b[U+0020 ×3]c");
    expect(written(" ")).toBe("[U+0020]");
    expect(written("one \n two\n  \nthree", "\n")).toBe("one[U+0020]\n[U+0020]two\n[U+0020 ×2]\nthree");
  });

  it("marks line feeds that end a text, and leaves those between lines", () => {
    expect(written("one\n\ntwo", "\n")).toBe("one\n\ntwo");
    expect(written("one\ntwo\n", "\n")).toBe("one\ntwo[U+000A]");
    expect(written("one\n\n", "\n")).toBe("one[U+000A ×2]");
  });

  it("says how many spaces a mark stands for, and where it is", () => {
    expect(segments("a  b")).toEqual([
      { at: 0, text: "a" },
      { at: 1, mark: "U+0020 ×2", name: "space, 2 times" },
      { at: 3, text: "b" },
    ]);
  });

  it("marks every space and every letter that is not a plain one where it has to be exact, and there alone", () => {
    const text = "a \u0441 b\u0441\n\u0441 c";
    expect(written(text, "\n", { from: 3, to: 7 })).toBe("a \u0441[U+0020]b\u0441[U+0441]\n\u0441 c");
    expect(written(text, "\n")).toBe(text);
  });

  it("does not count a plain space as hidden, or a note would come and go while someone types", () => {
    expect(hasHidden("a ")).toBe(false);
    expect(hasHidden("a  b\u200B")).toBe(true);
  });
});

describe("canLookAlike", () => {
  it("holds for two texts that differ in what cannot be seen, or in a letter that resembles a plain one", () => {
    for (const [one, other] of [
      ["example/repo ", "example/repo"],
      ["a b", "ab"],
      ["a\u200Bb", "ab"],
      ["a\nb", "a b"],
      ["wyrd-\u0441ompany", "wyrd-company"],
      ["Caf\u00E9", "Cafe\u0301"],
      ["p\u0430yp\u0430l ", "paypal"],
      ["rep\u03BF", "rep\u043E"],
      ["Wait\u2026", "Wait..."],
      ["\uFB01rst", "first"],
      ["a \u2013 b", "a \u2014 b"],
    ])
      expect([canLookAlike(one, other), canLookAlike(other, one)], `${one}|${other}`).toEqual([true, true]);
  });

  it("does not hold for the same text, or for two that a reader tells apart", () => {
    for (const [one, other] of [
      ["example/repo", "example/repo"],
      ["example/repo", "example/other"],
      ["merge", "merges"],
      ["Wait for CI", "Wait for the CI"],
      ["\u65E5\u672C", "\u4E2D\u56FD"],
      ["\u043F\u043E\u0442", "\u043A\u043E\u0442"],
      ["\u00E9t\u00E9", "\u00E8t\u00E8"],
    ])
      expect(canLookAlike(one, other), `${one}|${other}`).toBe(false);
  });
});

it("finds the texts of a comparison that can be taken for one on the other side", () => {
  const found = lookAlikes(["merge ", "release", "Do not merge until"], ["merge", "deploy", "Do notmerge until"]);
  expect(Object.fromEntries(found)).toEqual({
    "merge ": { from: 5, to: 6 },
    merge: { from: 5, to: 5 },
    "Do not merge until": { from: 6, to: 7 },
    "Do notmerge until": { from: 6, to: 6 },
  });
});

it("finds where letters outside the basic plane differ, and never the middle of one", () => {
  // Two letters that share the first of their two UTF-16 units, and two that share the second.
  for (const [one, other] of [
    ["\u{1D5BA}", "\u{1D68A}"],
    ["\u{1D5BA}", "\u{1F5BA}"],
  ]) {
    const [before, after] = [`x${one} y`, `x${other} y`];
    const found = lookAlikes([before], [after]);
    for (const [text, letter] of [
      [before, one],
      [after, other],
    ]) {
      expect(found.get(text)).toEqual({ from: 1, to: 3 });
      expect(segments(text, "", found.get(text)).slice(0, 2)).toEqual([
        { at: 0, text: "x" },
        { at: 1, mark: codePoint(letter), name: "not a plain letter", shown: letter },
      ]);
    }
  }
});
