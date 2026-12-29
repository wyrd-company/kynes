// The queries and their keys, shared by every view so a change in one refreshes the others.

import { queryOptions, useQuery } from "@tanstack/react-query";
import { api } from "@/lib/api";

export const meQuery = queryOptions({ queryKey: ["me"], queryFn: api.me, staleTime: 30_000 });

export const tokensQuery = (state: "live" | "all") =>
  queryOptions({ queryKey: ["tokens", state], queryFn: () => api.tokens(state) });

export const tokenQuery = (id: string) =>
  queryOptions({ queryKey: ["tokens", "item", id], queryFn: () => api.token(id) });

export const requestsQuery = (state: "pending" | "all") =>
  queryOptions({ queryKey: ["requests", state], queryFn: () => api.requests(state) });

export const requestQuery = (id: string) =>
  queryOptions({ queryKey: ["requests", "item", id], queryFn: () => api.request(id) });

export const vouchersQuery = (state: "live" | "all") =>
  queryOptions({ queryKey: ["vouchers", state], queryFn: () => api.vouchers(state) });

export const voucherQuery = (id: string) =>
  queryOptions({ queryKey: ["vouchers", "item", id], queryFn: () => api.voucher(id) });

export const templatesQuery = queryOptions({ queryKey: ["templates"], queryFn: api.templates });

export const templateQuery = (id: string) =>
  queryOptions({ queryKey: ["templates", "item", id], queryFn: () => api.template(id) });

export const templateRevisionsQuery = (id: string) =>
  queryOptions({ queryKey: ["templates", "revisions", id], queryFn: () => api.templateRevisions(id) });

export const clientCasQuery = queryOptions({ queryKey: ["client-cas"], queryFn: api.clientCas });

export const clientKeysQuery = queryOptions({ queryKey: ["client-keys"], queryFn: api.clientKeys });

export const grantNamesQuery = queryOptions({ queryKey: ["grant-names"], queryFn: api.grantNames });

export function useMe() {
  return useQuery(meQuery);
}
