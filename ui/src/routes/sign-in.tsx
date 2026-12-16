import { CircleAlertIcon, KeyRoundIcon, LogInIcon } from "lucide-react";
import { PageHeading } from "@/components/page";
import { Alert, AlertDescription, AlertTitle } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { VisibleText } from "@/components/visible-text";
import { CLAIM, DEFAULT_CLAIM, refusalText, SIGN_IN_URL } from "@/lib/sign-in";

/** Text with the claim's name in place of each {@link CLAIM}, shown as plain text with any hidden character marked. */
function WithClaim({ text, claim }: { text: string; claim: string }) {
  const parts = text.split(CLAIM);
  return parts.map((part, index) => (
    // biome-ignore lint/suspicious/noArrayIndexKey: the parts of a fixed text never reorder.
    <span key={index}>
      {part}
      {index < parts.length - 1 && (
        <code className="font-mono break-all">
          <VisibleText text={claim} />
        </code>
      )}
    </span>
  ));
}

/** Signing in, and why a sign-in was refused. `refused` and `claim` come from a link anyone can write, so they are only ever shown as text. */
export function SignIn({ refused, claim }: { refused?: string; claim?: string }) {
  const refusal = refused ? refusalText(refused) : null;
  const claimName = claim || DEFAULT_CLAIM;
  return (
    <main id="main" className="mx-auto flex min-h-dvh max-w-md flex-col justify-center px-4 py-12">
      <p className="text-primary mb-6 flex items-center gap-2 text-lg font-semibold tracking-tight">
        <KeyRoundIcon aria-hidden className="size-5" />
        Kynes
      </p>
      <PageHeading title="Sign in" />
      <p className="text-muted-foreground -mt-2 mb-6">
        Sign in to create your signing key, issue tokens that grant your authority to agents, and revoke them.
      </p>
      {refusal && (
        <Alert variant="destructive" className="mb-6">
          <CircleAlertIcon aria-hidden />
          <AlertTitle className="line-clamp-none">
            <WithClaim text={refusal.title} claim={claimName} />
          </AlertTitle>
          <AlertDescription>
            <p>
              <WithClaim text={refusal.body} claim={claimName} />
            </p>
          </AlertDescription>
        </Alert>
      )}
      <Button asChild size="lg" className="w-full">
        <a href={SIGN_IN_URL}>
          <LogInIcon aria-hidden />
          {refusal ? "Sign in again" : "Sign in"}
        </a>
      </Button>
    </main>
  );
}
