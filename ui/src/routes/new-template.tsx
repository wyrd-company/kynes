import { Link, useNavigate } from "@tanstack/react-router";
import type { ReactNode } from "react";
import { BackLink } from "@/components/back-link";
import { LoadedNow } from "@/components/loaded-now";
import { PageHeading } from "@/components/page";
import { LinkedTemplateEditor, NewTemplateEditor } from "@/components/save-as-template";
import type { Template } from "@/lib/api";
import { tokenQuery, voucherQuery } from "@/lib/queries";
import { emptyTemplateForm, formFromToken, formFromVoucher, type TemplateForm } from "@/lib/template-form";

/** A new template, blank or with what the operator's token with the id `token` holds. */
export function NewTemplateView({ token, voucher }: { token?: string; voucher?: string }) {
  if (voucher !== undefined)
    return (
      <LoadedNow
        query={voucherQuery(voucher)}
        title="New template"
        missing={{
          title: "Voucher not found",
          text: "You have no voucher with that id.",
          action: <Link to="/vouchers">See your vouchers</Link>,
        }}
      >
        {(found) => (
          <NewTemplate initialForm={formFromVoucher(found)} source={`voucher:${voucher}`} voucher={voucher}>
            <p>Save the voucher's terms and limits for reuse. Empty the grant values that vary.</p>
          </NewTemplate>
        )}
      </LoadedNow>
    );
  if (token === undefined)
    return (
      <NewTemplate initialForm={emptyTemplateForm()}>
        <p>
          A template saves what a token grants, so you can start the next one from it. It grants nothing by itself:
          every token made from it is signed on its own.
        </p>
      </NewTemplate>
    );
  return (
    <LoadedNow
      query={tokenQuery(token)}
      title="New template"
      missing={{
        title: "Token not found",
        text: "You have no token with that id.",
        action: <Link to="/tokens">See your tokens</Link>,
      }}
    >
      {(found) => (
        <NewTemplate initialForm={formFromToken(found)} source={`token:${token}`}>
          <p>
            The template keeps what the token holds, except who it is for. Empty the values that vary. The token stays
            as it is.
          </p>
        </NewTemplate>
      )}
    </LoadedNow>
  );
}

function NewTemplate({
  initialForm,
  children,
  source,
  voucher,
}: {
  initialForm: TemplateForm;
  children: ReactNode;
  source?: string;
  voucher?: string;
}) {
  const navigate = useNavigate();
  const onSaved = ({ id }: Template) => void navigate({ to: "/templates/$id", params: { id } });
  return (
    <>
      {voucher ? (
        <BackLink to="/vouchers/$id" params={{ id: voucher }}>
          Back to voucher
        </BackLink>
      ) : (
        <BackLink to="/templates">Back to templates</BackLink>
      )}
      <PageHeading title="New template" />
      {source ? (
        <LinkedTemplateEditor source={source} initial={initialForm} intro={children} onSaved={onSaved} />
      ) : (
        <NewTemplateEditor initialForm={initialForm} intro={children} onSaved={onSaved} />
      )}
    </>
  );
}
