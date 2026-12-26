import { BanIcon } from "lucide-react";
import { type ReactNode, useRef } from "react";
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
  failure,
}: {
  label: string;
  isPending: boolean;
  onConfirm: () => void;
  kind?: RequestKind;
  disabled?: boolean;
  failure?: ReactNode;
}) {
  const trigger = useRef<HTMLButtonElement>(null);
  const confirmed = useRef(false);
  return (
    <>
      {failure}
      <AlertDialog>
        <AlertDialogTrigger asChild>
          <Button
            ref={trigger}
            type="button"
            variant="outline"
            className="text-destructive"
            disabled={isPending || disabled}
          >
            <SteadyLabel
              icon={<BanIcon aria-hidden />}
              labels={["Deny request", "Denying…"]}
              shown={isPending ? "Denying…" : "Deny request"}
            />
          </Button>
        </AlertDialogTrigger>
        <AlertDialogContent
          onCloseAutoFocus={(event) => {
            if (!confirmed.current) return;
            confirmed.current = false;
            // A fast refusal can arrive before the confirmation dialog finishes closing.
            const notice = trigger.current?.previousElementSibling;
            if (!(notice instanceof HTMLElement) || notice.getAttribute("role") !== "alert") return;
            event.preventDefault();
            notice.focus();
          }}
        >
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
            <AlertDialogAction
              onClick={() => {
                confirmed.current = true;
                onConfirm();
              }}
            >
              Deny request
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </>
  );
}
