// Shows the characters of untrusted text that would otherwise be invisible or would change how the text around them looks: control characters such as a carriage return, the marks and overrides that change the direction of text, zero-width characters, and spaces other than the plain space. Labels, grant values, directives and the preview come from people and agents, and an operator must see what they hold, not what they appear to hold.

/** A run of text or one hidden character, with `at`, its offset in the text. */
export type Segment = { at: number; text: string } | { at: number; mark: string; name: string };

const NAMES: Record<string, string> = {
  "U+0009": "tab",
  "U+000A": "line feed",
  "U+000D": "carriage return",
  "U+001B": "escape",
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

/**
 * Splits `text` into runs of plain text and marks for hidden characters. `keep` lists characters to leave as they are, such as the line feed in text shown over several lines.
 */
export function segments(text: string, keep = ""): Segment[] {
  const out: Segment[] = [];
  let plain = "";
  let start = 0;
  let at = 0;
  for (const char of text) {
    if (isHidden(char) && !keep.includes(char)) {
      if (plain) out.push({ at: start, text: plain });
      plain = "";
      const mark = codePoint(char);
      out.push({ at, mark, name: NAMES[mark] ?? "invisible character" });
      start = at + char.length;
    } else {
      plain += char;
    }
    at += char.length;
  }
  if (plain) out.push({ at: start, text: plain });
  return out;
}

export function hasHidden(text: string, keep = ""): boolean {
  return segments(text, keep).some((segment) => "mark" in segment);
}
