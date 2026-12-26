// Shows the characters of untrusted text that would otherwise be invisible or would change how the text around them looks: control characters such as a carriage return, the marks and overrides that change the direction of text, zero-width characters, spaces other than the plain space, and plain spaces where nobody can see them. Labels, grant values, directives and the preview come from people and agents, and an operator must see what they hold, not what they appear to hold.

/**
 * A run of text, or a mark for what cannot be seen as it is, with `at`, its offset in the text. A mark stands for one character or several of the
 * same in a row. `shown` is the character itself when it can be seen and taken for another.
 */
export type Segment = { at: number; text: string } | { at: number; mark: string; name: string; shown?: string };

const NAMES: Record<string, string> = {
  "U+0009": "tab",
  "U+000A": "line feed",
  "U+000D": "carriage return",
  "U+001B": "escape",
  "U+0020": "space",
  "U+007F": "delete",
  "U+0085": "next line",
  "U+00A0": "no-break space",
  "U+00AD": "soft hyphen",
  "U+061C": "Arabic letter mark",
  "U+180E": "Mongolian vowel separator",
  "U+200B": "zero-width space",
  "U+200C": "zero-width non-joiner",
  "U+200D": "zero-width joiner",
  "U+200E": "left-to-right mark",
  "U+200F": "right-to-left mark",
  "U+2028": "line separator",
  "U+2029": "paragraph separator",
  "U+202A": "left-to-right embedding",
  "U+202B": "right-to-left embedding",
  "U+202C": "pop directional formatting",
  "U+202D": "left-to-right override",
  "U+202E": "right-to-left override",
  "U+2060": "word joiner",
  "U+2066": "left-to-right isolate",
  "U+2067": "right-to-left isolate",
  "U+2068": "first strong isolate",
  "U+2069": "pop directional isolate",
  "U+FEFF": "zero-width no-break space",
};

// Control (Cc), format (Cf), line and paragraph separators, unassigned or private code points, and every space but U+0020.
const HIDDEN = /[\p{Cc}\p{Cf}\p{Zl}\p{Zp}\p{Co}\p{Cn}]|(?! )\p{Zs}/u;

/** The code point as `U+XXXX`. */
export function codePoint(char: string): string {
  return `U+${(char.codePointAt(0) ?? 0).toString(16).toUpperCase().padStart(4, "0")}`;
}

export function isHidden(char: string): boolean {
  return HIDDEN.test(char);
}

/** A part of a text, from one offset up to another. */
export interface Stretch {
  from: number;
  to: number;
}

const NOWHERE: Stretch = { from: 0, to: 0 };

/** The spaces that a reader cannot see, or cannot count: at an end, more than one together, or beside a line break. A page draws one space or none for them. */
const UNSEEN_SPACES = /^ +| +$| {2,}| +(?=\n)|(?<=\n) +/g;
/** Line feeds at the end of a text, which a page does not draw either. */
const UNSEEN_LINE_FEEDS = /\n+$/g;

/**
 * Splits `text` into runs of plain text and marks for what cannot be seen in it. `keep` lists characters to leave as they are, such as the line feed
 * in text shown over several lines. In the stretch `exact`, where the text differs from one that can look the same, every space is marked and so is
 * every letter that is not a plain one.
 */
export function segments(text: string, keep = "", exact: Stretch = NOWHERE): Segment[] {
  /** The marks for runs of one character, by where they start. */
  const runs = new Map<number, number>();
  for (const { index, 0: run } of text.matchAll(UNSEEN_SPACES)) runs.set(index, run.length);
  for (const { index, 0: run } of text.matchAll(/ +/g))
    if (index < exact.to && index + run.length > exact.from) runs.set(index, run.length);
  for (const { index, 0: run } of text.matchAll(UNSEEN_LINE_FEEDS)) runs.set(index, run.length);

  const out: Segment[] = [];
  let plain = "";
  let start = 0;
  let at = 0;
  const mark = (length: number, segment: { mark: string; name: string; shown?: string }) => {
    if (plain) out.push({ at: start, text: plain });
    plain = "";
    out.push({ at, ...segment });
    at += length;
    start = at;
  };
  while (at < text.length) {
    const char = String.fromCodePoint(text.codePointAt(at) ?? 0);
    const point = codePoint(char);
    const run = runs.get(at);
    if (run !== undefined) {
      const name = NAMES[point];
      mark(run, run === 1 ? { mark: point, name } : { mark: `${point} ×${run}`, name: `${name}, ${run} times` });
    } else if (isHidden(char) && !keep.includes(char)) {
      mark(char.length, { mark: point, name: NAMES[point] ?? "invisible character" });
    } else if (at >= exact.from && at < exact.to && !isPlain(char)) {
      mark(char.length, { mark: point, name: "not a plain letter", shown: char });
    } else {
      plain += char;
      at += char.length;
    }
  }
  if (plain) out.push({ at: start, text: plain });
  return out;
}

/** Whether a character would be invisible wherever it is. A plain space is none, since most of them are followed by a word soon. */
export function hasHidden(text: string, keep = ""): boolean {
  return [...text].some((char) => isHidden(char) && !keep.includes(char));
}

/** A printable character of ASCII, or a line feed. */
const isPlain = (char: string) => /[\n -~]/.test(char);

/** The scripts whose letters whoever reads them tells from each other. */
const SCRIPTS = ["Latin", "Greek", "Cyrillic", "Arabic", "Hebrew", "Han", "Hiragana", "Katakana", "Hangul"].map(
  (script) => new RegExp(`\\p{Script=${script}}`, "u"),
);

/** Whether one letter may resemble another, such as the Cyrillic с the Latin c, or the Greek ο the Cyrillic о. Two plain ones do not. */
function canResemble(one: string, other: string): boolean {
  if (one === other) return true;
  if (isPlain(one) || isPlain(other)) return isPlain(one) !== isPlain(other);
  return !SCRIPTS.some((script) => script.test(one) && script.test(other));
}

/**
 * Whether two different texts can look the same: they differ in nothing but spaces and hidden characters, in how the same letters are written, such as
 * an accent or three dots as one character or as more, or in letters that resemble each other.
 */
export function canLookAlike(one: string, other: string): boolean {
  if (one === other) return false;
  const [a, b] = [one, other].map((text) =>
    [...text.normalize("NFKC")].filter((char) => char !== " " && !isHidden(char)),
  );
  return a.length === b.length && a.every((char, index) => canResemble(char, b[index]));
}

/** Where `one` differs from `other`: what is left of it without the whole characters that they share at the beginning and at the end. */
function difference(one: string, other: string): Stretch {
  const [a, b] = [[...one], [...other]];
  const shorter = Math.min(a.length, b.length);
  let start = 0;
  while (start < shorter && a[start] === b[start]) start++;
  let end = 0;
  while (end < shorter - start && a[a.length - 1 - end] === b[b.length - 1 - end]) end++;
  const length = (chars: string[]) => chars.join("").length;
  return { from: length(a.slice(0, start)), to: one.length - length(a.slice(a.length - end)) };
}

/** Of the texts on the two sides of a comparison, those that can look like one on the other side, each with where it differs. */
export function lookAlikes(before: string[], after: string[]): Map<string, Stretch> {
  const found = new Map<string, Stretch>();
  const add = (one: string, other: string) => {
    const { from, to } = difference(one, other);
    const known = found.get(one);
    found.set(one, known ? { from: Math.min(from, known.from), to: Math.max(to, known.to) } : { from, to });
  };
  for (const one of before)
    for (const other of after)
      if (canLookAlike(one, other)) {
        add(one, other);
        add(other, one);
      }
  return found;
}
