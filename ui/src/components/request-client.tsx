import { Badge } from "@/components/ui/badge";
import type { RequestEntry } from "@/lib/api";

/** The client a request came from. A request from before clients were authenticated says that nobody authenticated it. */
export function RequestClient({ client }: Pick<RequestEntry, "client">) {
  if (client === null) return <Badge variant="warning">Client not authenticated</Badge>;
  return (
    <span className="wrap-anywhere">
      From client <span className="font-mono">{client}</span>
    </span>
  );
}
