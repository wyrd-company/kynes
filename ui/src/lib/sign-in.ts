// Everything the interface knows about signing in, in one place: the endpoints of the sign-in part of the HTTP interface, and the reasons a sign-in is refused. The service sends a refused sign-in to `/sign-in?refused=<reason>`, and for `missing-claim` and `invalid-handle` adds `claim=<the configured claim name>`. Anyone can write such a link, so both are read as plain text.

/** Where the browser goes to sign in. It is a page load, not a request from script, because the provider's pages follow. */
export const SIGN_IN_URL = "/auth/login";

export type Refusal = "missing-claim" | "invalid-handle" | "failed";

/** Where the claim's name goes in a {@link RefusalText}. */
export const CLAIM = "{claim}";

/** The claim to name when the link does not say which: the one the service uses unless configured otherwise. */
export const DEFAULT_CLAIM = "operator";

export interface RefusalText {
  /** Text in which {@link CLAIM} stands for the claim's name. */
  title: string;
  /** Text in which {@link CLAIM} stands for the claim's name. */
  body: string;
}

/** Why a sign-in was refused, in the operator's words. A reason the interface does not know reads as a failure. */
export function refusalText(reason: string): RefusalText {
  switch (reason) {
    case "missing-claim":
      return {
        title: `Your account has no ${CLAIM} claim`,
        body: `Kynes knows each operator by the ${CLAIM} claim of their account, and the account you signed in with has none. Ask whoever runs your sign-in provider to give your account the ${CLAIM} claim, with your handle as its value, then sign in again.`,
      };
    case "invalid-handle":
      return {
        title: `Your ${CLAIM} claim is not a handle`,
        body: `The ${CLAIM} claim of the account you signed in with is not a valid handle. A handle uses lower-case letters, digits and hyphens, and starts with a letter or a digit. Ask whoever runs your sign-in provider to correct it, then sign in again.`,
      };
    default:
      return {
        title: "Signing in did not complete",
        body: "The sign-in provider did not confirm who you are, or the sign-in took too long. Sign in again.",
      };
  }
}

/** The reason and claim of a refused sign-in, read from the page's query string as plain text. */
export function readRefusal(search: string): { refused?: string; claim?: string } {
  const params = new URLSearchParams(search);
  return { refused: params.get("refused") ?? undefined, claim: params.get("claim") ?? undefined };
}
