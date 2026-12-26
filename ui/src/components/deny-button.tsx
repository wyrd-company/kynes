import { BanIcon } from "lucide-react";
import { SteadyLabel } from "@/components/steady-label";
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
  AlertDialogTrigger,
} from "@/components/ui/alert-dialog";
import { Button } from "@/components/ui/button";
import { VisibleText } from "@/components/visible-text";
import type { RequestKind } from "@/lib/api";

export function DenyButton({
  label,
  isPending,
  onConfirm,
  kind = "token",
  disabled = false,
}: {
  label: string;
  isPending: boolean;
  onConfirm: () => void;
  kind?: RequestKind;
  disabled?: boolean;
}) {
  return (
    <AlertDialog>
      <AlertDialogTrigger asChild>
        <Button type="button" variant="outline" className="text-destructive" disabled={isPending || disabled}>
          <SteadyLabel
            icon={<BanIcon aria-hidden />}
            labels={["Deny request", "Denying…"]}
            shown={isPending ? "Denying…" : "Deny request"}
          />
        </Button>
      </AlertDialogTrigger>
      <AlertDialogContent>
        <AlertDialogHeader>
          <AlertDialogTitle>
            {kind === "template" ? "Deny the proposal for " : "Deny "}
            <VisibleText text={label} />?
          </AlertDialogTitle>
          <AlertDialogDescription>
            {kind === "template"
              ? "Denying cannot be undone. Nothing will be saved."
              : kind === "voucher"
                ? "Denying cannot be undone. This voucher will never be activated. The agent can submit a new request if it still needs authority."
                : "Denying cannot be undone. No token will be signed for this request, and the agent will need to submit a new request if it still needs authority."}
          </AlertDialogDescription>
        </AlertDialogHeader>
        <AlertDialogFooter>
          <AlertDialogCancel>Cancel</AlertDialogCancel>
          <AlertDialogAction onClick={onConfirm}>Deny request</AlertDialogAction>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  );
}
