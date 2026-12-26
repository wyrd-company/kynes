import { type QueryKey, type UseQueryOptions, useQuery } from "@tanstack/react-query";
import { CircleAlertIcon, RotateCwIcon } from "lucide-react";
import { type ReactNode, useState } from "react";
import { PageHeading } from "@/components/page";
import { Alert, AlertDescription, AlertTitle } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { ApiError, describeError } from "@/lib/api";

/**
 * A view that starts from what the service holds when it opens, such as a form. What was fetched for another view may be older, so it waits for
 * an answer of its own. It keeps that one: a later answer would change what the operator has seen under what they are writing.
 */
export function LoadedNow<Data, Key extends QueryKey>({
  query,
  title,
  missing,
  children,
}: {
  query: UseQueryOptions<Data, Error, Data, Key>;
  /** The view's heading while there is nothing else to show. */
  title: string;
  /** What to say when the service does not know it. */
  missing: { title: string; text: string; action: ReactNode };
  children: (data: Data) => ReactNode;
}) {
  const [opened, setOpened] = useState<{ data: Data } | null>(null);
  const found = useQuery({ ...query, enabled: !opened, refetchOnMount: "always" });
  if (opened) return children(opened.data);
  if (found.isFetchedAfterMount && found.data !== undefined && !found.isError) setOpened({ data: found.data });
  if (found.isFetchedAfterMount && found.isError) {
    const isMissing = found.error instanceof ApiError && found.error.status === 404;
    return (
      <>
        <PageHeading title={title} />
        <Alert variant="destructive">
          <CircleAlertIcon aria-hidden />
          <AlertTitle>{isMissing ? missing.title : "This could not be loaded"}</AlertTitle>
          <AlertDescription>
            <p>{isMissing ? missing.text : describeError(found.error)}</p>
            {isMissing ? (
              <Button asChild variant="outline" size="sm" className="mt-2">
                {missing.action}
              </Button>
            ) : (
              <Button variant="outline" size="sm" className="mt-2" onClick={() => found.refetch()}>
                <RotateCwIcon aria-hidden />
                Try again
              </Button>
            )}
          </AlertDescription>
        </Alert>
      </>
    );
  }
  return (
    <>
      <PageHeading title={title} />
      <div role="status" aria-busy="true" aria-label="Loading" className="bg-card rounded-lg border p-6">
        <div className="bg-muted mb-3 h-6 w-64 max-w-full animate-pulse rounded" />
        <div className="bg-muted h-4 w-96 max-w-full animate-pulse rounded" />
      </div>
    </>
  );
}
