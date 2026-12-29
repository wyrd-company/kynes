// What an operator writes to trust a client: a client's name, and a certificate authority to add.

import { ApiError, describeError, type NewClientCa } from "@/lib/api";
import { type Errors, labelError, sentence } from "@/lib/token-form";

/** A client's name, which the label of an individual key and the principal of a certificate both are. */
const CLIENT_NAME = /^[a-z0-9][a-z0-9_-]{0,62}$/;

export const CLIENT_NAME_RULE =
  "Use 1 to 63 lower-case letters, digits, underscores and hyphens, starting with a letter or a digit.";

/** Why `label` cannot name an approved key, or nothing when it can. */
export function clientNameError(label: string): string | undefined {
  if (!label) return "Give the client a name.";
  return CLIENT_NAME.test(label) ? undefined : CLIENT_NAME_RULE;
}

export interface CaForm {
  label: string;
  source: "pasted" | "url";
  publicKey: string;
  url: string;
  /** The allowed principals as written, one on each line. */
  principals: string;
}

export const emptyCaForm = (): CaForm => ({ label: "", source: "pasted", publicKey: "", url: "", principals: "" });

/** The form's fields in the order they are on the page. */
export const CA_FIELDS = ["label", "publicKey", "url", "principals", "form"];

/** Each line that is not blank is one whole name, so a malformed line fails the check instead of allowing other names, or any. */
const principalsIn = (text: string) =>
  text
    .split("\n")
    .map((line) => line.trim())
    .filter(Boolean);

/** What the interface checks before it asks the service, which checks the key and the URL. */
export function caErrors(form: CaForm): Errors {
  const errors: Errors = {};
  const label = labelError(form.label.trim(), "Give the CA a label, so every operator knows which one it is.");
  if (label) errors.label = label;
  if (form.source === "pasted" && !form.publicKey.trim()) errors.publicKey = "Paste the CA's OpenSSH public key.";
  if (form.source === "url" && !form.url.trim()) errors.url = "Give the HTTPS URL of the CA's public key.";
  const principals = principalsIn(form.principals);
  const wrong = principals.find((name) => clientNameError(name));
  const twice = principals.find((name, index) => principals.indexOf(name) < index);
  if (wrong !== undefined)
    errors.principals = `“${wrong}” cannot be a client's name. Put one name on each line. ${CLIENT_NAME_RULE}`;
  else if (twice !== undefined) errors.principals = `${twice} is listed twice.`;
  return errors;
}

/** The CA the form describes. Without principals it names none, which allows any. */
export function toNewCa(form: CaForm): NewClientCa {
  const principals = principalsIn(form.principals);
  return {
    label: form.label.trim(),
    ...(form.source === "url" ? { url: form.url.trim() } : { "public-key": form.publicKey.trim() }),
    ...(principals.length > 0 && { "allowed-principals": principals }),
  };
}

/** The service's refusal of what `form` sent, by the field it is about. */
export function caRefusal(error: unknown, form: CaForm): Errors {
  const source = form.source === "url" ? "url" : "publicKey";
  if (error instanceof ApiError) {
    if (error.code === "client-ca-exists") return { [source]: error.message };
    if (error.code === "client-ca-fetch-failed") return { url: describeError(error) };
    if (error.code === "invalid-request") {
      const field = error.field?.replace(/\[\d+\]$/, "") ?? "";
      const keys: Errors = {
        label: "label",
        "public-key": "publicKey",
        url: "url",
        "allowed-principals": "principals",
      };
      return { [keys[field] ?? "form"]: sentence(error.message) };
    }
  }
  return { form: describeError(error) };
}
