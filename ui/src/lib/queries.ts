// The queries and their keys, shared by every view so a change in one refreshes the others.

import { queryOptions, useQuery } from "@tanstack/react-query";
import { api } from "@/lib/api";

export const meQuery = queryOptions({ queryKey: ["me"], queryFn: api.me, staleTime: 30_000 });

export const tokensQuery = (state: "live" | "all") =>
  queryOptions({ queryKey: ["tokens", state], queryFn: () => api.tokens(state) });

export const grantNamesQuery = queryOptions({ queryKey: ["grant-names"], queryFn: api.grantNames });

export function useMe() {
  return useQuery(meQuery);
}
