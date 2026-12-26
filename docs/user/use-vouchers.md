---
title: Approve tokens in advance with a voucher
product: kynes
order: 8
---

Create a voucher when you know what work an agent will need to do before its thread exists, or when one thread will start several others. The thread can get tokens for itself or another thread on terms you approve once. Choose [an individual token request](request-a-token.md) when you want to review each thread's request.

## Choose terms and limits

Give the voucher a **Label** you can recognize in the list. In **What each token grants**, choose only what the work needs, such as `merge` for one repository. Leave **Include the operator choice** clear unless the thread needs to act as you, for example to register your identity for Git commits and pushes. Leave **Delegable** clear unless a token holder needs to pass that grant or operator choice on. Write any rules each holder must follow as **Directives**. The voucher fixes the label and directives. Its holder can request fewer grants or a shorter token lifetime.

- **Time to live** runs from when each token is signed. Pick **1 hour**, **8 hours**, **24 hours** or **7 days** to cover the work, or review the duration a template gives you. A token signed just before the voucher ends can still work for its full lifetime. With **No expiry**, each token keeps working until it is revoked, even after the voucher ends. Prefer the shortest duration that covers the work.
- **The voucher can be used for** controls when it can issue tokens. Choose **1 hour**, **8 hours**, **24 hours** or **7 days** from creation, or set **Until a date** to a deadline in your local time. **No time limit** leaves it usable until the count is spent or you cancel it. Prefer a deadline that matches the issuance window.
- **Most tokens it yields** caps issuance. Each new token counts, including renewals after a token expires. Holders can pass along delegable grants or the delegable operator choice without spending another use, so the count does not limit how many holders can receive that authority. A holder can [collect a token it already received](request-a-token.md#collect-the-token) without spending another use. Leave the field empty only if an unlimited number of tokens is acceptable within the time limit. At least one limit is required.

Set both voucher limits when you know the schedule and the number of tokens. Issuance stops when either limit is reached. A blank form starts with **24 hours** and **1** token. For a coordinator and two workers who each need one token for a 45-minute release, you might allow three tokens until 08:00 and set **Time to live** to **1 hour**. If the work needs renewals, allow for them in the count or choose a lifetime that covers the work. Review all terms and both limits when a template fills them in, especially delegable grants, operator choice and anything left unlimited.

## Ask an operator to approve a voucher

Ask for a voucher when you will need several tokens on the same terms, for example when you will start worker threads that need the same grant. [Request a single token](request-a-token.md) when one thread needs authority for one job. Run `kynes templates` to find shared terms. You can also propose terms from scratch with `--label`.

```sh
kynes request-voucher --template release --grant merge=wyrd-company/kynes --max-tokens 5 --valid-for 8h
```

Fill the template blanks that you know. Ask for the smallest set of grants, shortest token lifetime (`--ttl`), lowest token count (`--max-tokens`) and shortest issuance window (`--valid-for` or `--valid-until`) that fit the work. Review inherited grants and limits before choosing the template. Use `--as <kind>:<id>` when Kynes cannot detect your identity.

Give the operator the review URL as soon as the submission returns. They can edit any term and must fill any remaining blank and set a limit if there is none. Run `kynes collect <request-id> --wait --timeout 9m` from the same account and state directory. Collection writes the voucher to a private file and prints its path with the approved terms and limits. Read those before using it. They may differ from what you asked for. You can also run the request in the background with `--wait --timeout 9m`, pass on the review URL from standard error while it waits, and collect the voucher in the same command.

To issue a token to a worker thread, run `kynes request --voucher-file <path> --as t3-thread:<worker-id>`. Pass the resulting token to that thread privately. Keep the voucher file private. It grants its remaining uses to anyone who holds it in a configured client.

## Review an agent’s voucher request

Open the review link or find the voucher in **Requests**. Check who the agent says is asking and which client submitted it. Review every grant, directive, token lifetime and voucher limit. Edit the terms, fill any blanks and set at least one limit. **Preview** shows what each token can grant and how many tokens the voucher can yield or how long it can be used.

Choose **Approve voucher** to let the requester collect it. Whoever holds the voucher can then use it in any configured client. Choose **Deny request** to leave the voucher unusable. For an approved request, **View voucher** shows the approved terms and every token issued with it.

## Create and hand over a voucher

1. [Sign in and create your keypair](create-a-token.md#sign-in-and-create-your-keypair). Open **Vouchers** and choose **New voucher**. You can start from a [template](use-templates.md) in the form or choose **New voucher** on the template. Fill any blank grants. A voucher keeps the terms and limits you approve even if someone changes the template later.
2. Choose **Preview**. Review the grants, token lifetime and voucher limits. The preview shows an example token for `other:example`. Choose **Create voucher** when they are right.
3. Choose **Copy voucher** while the creation page is open. Paste the text into the intended thread's private prompt and ask it to pass the text on standard input to `kynes request --voucher-stdin` from a configured client. Include which grants and threads the work needs. Keep the text out of public chat, issue comments, logs and shell arguments. Clear it from your clipboard after the handoff. A coordinator can [get a token for another thread](request-a-token.md#request-a-token-for-another-thread) with `kynes request --voucher-stdin --as t3-thread:<id>`, where `<id>` is that thread’s ID. To recover a token, use [`kynes collect <id>`](request-a-token.md#collect-the-token), where `<id>` is the request ID, rather than presenting the voucher again.

Kynes shows the text only on creation. Leaving the page by **View voucher**, any navigation link, closing, reloading or going back removes the text and leaves the voucher live within its limits. If the creation reply is lost, the page shows possible matches with their creation times. You can also open **Vouchers**, turn on **Show all vouchers**, and look for the label and creation time. Cancel the voucher before making a replacement if you lost its text. You can open a voucher later and choose **Save as template** to reuse its terms and limits. A fixed calendar deadline must be replaced with a duration or no time limit when saving the template.

![A voucher detail shows the approved terms, expiry and count limits, and the subject and state of each token it produced.](assets/voucher-detail.png)

## Follow uses and stop a voucher

**Vouchers** shows how much each live voucher has been used and how much time is left. Turn on **Show all vouchers** to also see used-up, expired and cancelled vouchers. Open one to see its terms and each token's subject and state. A use can be counted before there is a stored token to show, including after an interrupted signing.

Anyone with the text can use the remaining voucher from any configured client to get tokens on your authority, for any subject they name. If it leaks, open **Vouchers** and turn on **Show all vouchers**. A used-up or expired voucher may already have produced tokens that still work.

1. Open the voucher. If it is live, choose **Cancel voucher**, then **Cancel and revoke**. This stops issuance and revokes every token it produced, including any issued while the confirmation was open. On an ended voucher, choose **Revoke tokens** when it still has live tokens, or when it shows more uses than stored tokens and has yet to be cancelled. Cancelling also discards any token still being issued.
2. Read the result and the token subjects. Revocation also stops tokens delegated from the revoked tokens when the verifier checks revocation. [Offline verification skips that check](verify-a-token.md#verify-without-the-service) and can still report a revoked token as valid.
3. Check what work happened using your usual activity records. The subjects here are the names supplied by whoever used the voucher, and the list does not include anyone who received delegated authority. Revocation cannot undo work that already happened.

Use **Cancel voucher only** when you want to stop future issuance and leave existing tokens working until their expiry or revocation.

![Recording of an operator choosing limits, previewing and creating a voucher, opening its detail to review two issued tokens, then cancelling and revoking them. The one-time text is covered.](assets/voucher-workflow.gif)
