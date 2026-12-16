import { CircleAlertIcon, KeyRoundIcon, LogInIcon } from "lucide-react";
import { PageHeading } from "@/components/page";
import { Alert, AlertDescription, AlertTitle } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { refusalText, SIGN_IN_URL } from "@/lib/sign-in";

/** Signing in, and why a sign-in was refused. */
export function SignIn({ refused }: { refused?: string }) {
  const refusal = refused ? refusalText(refused) : null;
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
          <AlertTitle className="line-clamp-none">{refusal.title}</AlertTitle>
          <AlertDescription>
            <p>{refusal.body}</p>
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
