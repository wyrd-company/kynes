import { useQuery } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { PlusIcon } from "lucide-react";
import { useId } from "react";
import { PageHeading } from "@/components/page";
import { Alert, AlertDescription, AlertTitle } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { Label } from "@/components/ui/label";
import { Switch } from "@/components/ui/switch";
import { VisibleText } from "@/components/visible-text";
import { VoucherStateBadge, voucherTime, voucherUses } from "@/components/voucher-contents";
import { describeError } from "@/lib/api";
import { vouchersQuery } from "@/lib/queries";
import { formatDateTime } from "@/lib/time";

export function VouchersView({ all, setAll }: { all: boolean; setAll: (next: boolean) => void }) {
  const vouchers = useQuery({ ...vouchersQuery(all ? "all" : "live"), refetchInterval: 15_000 });
  const switchId = useId();
  const now = new Date();

  return (
    <>
      <PageHeading title="Vouchers">
        <Button asChild>
          <Link to="/vouchers/new">
            <PlusIcon aria-hidden />
            New voucher
          </Link>
        </Button>
      </PageHeading>
      <div className="mb-4 flex items-center gap-3">
        <Switch id={switchId} checked={all} onCheckedChange={setAll} />
        <Label htmlFor={switchId} className="text-base font-normal">
          Show all vouchers
        </Label>
      </div>
      {vouchers.isPending ? (
        <div aria-label="Loading vouchers" aria-busy="true" role="status" className="bg-card rounded-lg border p-6">
          <div className="bg-muted h-6 w-40 animate-pulse rounded" />
        </div>
      ) : vouchers.isError ? (
        <Alert variant="destructive">
          <AlertTitle>Vouchers could not be loaded</AlertTitle>
          <AlertDescription>
            <p>{describeError(vouchers.error)}</p>
            <Button variant="outline" size="sm" className="mt-2" onClick={() => void vouchers.refetch()}>
              Try again
            </Button>
          </AlertDescription>
        </Alert>
      ) : vouchers.data.length === 0 ? (
        <div className="bg-card rounded-lg border px-6 py-10 text-center">
          <h2 className="text-lg font-semibold">{all ? "You have no vouchers" : "No live vouchers"}</h2>
          <p className="mx-auto mt-2 max-w-prose">
            {all
              ? "Create a voucher to approve tokens in advance."
              : "Show all vouchers to see any that are cancelled, used up or expired."}
          </p>
        </div>
      ) : (
        <ul aria-label={all ? "All vouchers" : "Live vouchers"} className="bg-card divide-y rounded-lg border">
          {vouchers.data.map((entry) => (
            <li key={entry.id}>
              <Link
                to="/vouchers/$id"
                params={{ id: entry.id }}
                className="hover:bg-accent focus-visible:outline-ring grid items-start gap-3 p-4 wrap-anywhere outline-offset-[-2px] focus-visible:outline-2 sm:grid-cols-[minmax(0,1fr)_12rem_15rem]"
              >
                <span>
                  <span className="text-primary block font-semibold underline underline-offset-4">
                    <VisibleText text={entry.label} />
                  </span>
                  <span className="block text-sm">Created {formatDateTime(entry["created-at"])}</span>
                </span>
                <span className="tabular-nums">{voucherUses(entry)}</span>
                <span className="flex flex-wrap items-center gap-x-3 gap-y-1">
                  <VoucherStateBadge state={entry.state} />
                  <span className="text-sm">{voucherTime(entry, now)}</span>
                </span>
              </Link>
            </li>
          ))}
        </ul>
      )}
    </>
  );
}
