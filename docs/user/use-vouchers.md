---
title: Approve tokens in advance with a voucher
product: kynes
order: 8
---

Create a voucher when you know what work an agent will need to do before its thread exists, or when one thread will start several others. The thread can get tokens for itself or another thread on terms you approve once. Choose [an individual token request](request-a-token.md) when you want to review each thread's request.

## Choose terms and limits

Choose the smallest set of grants the work needs, such as `merge` for one repository. Leave **Delegable** clear unless a token holder needs to pass that grant on. Add any directives each holder has to follow. Someone using the voucher can ask for fewer grants or a shorter token lifetime. The voucher fixes the label and directives.

- **Time to live** is how long each token works from the time it is signed. Set it long enough for the specific work. A token signed just before a voucher ends can still work for its full lifetime.
- **The voucher can be used for** is the window for getting tokens. Use a duration from creation, or choose a local date and time to stop at a deadline.
- **Most tokens it yields** is a separate cap. Count one for each thread or run that needs its own token, including the thread you give the voucher to if it needs one. A thread that lost its token can collect it again without spending another use.

Set both voucher limits when you know the schedule and the number of threads. Either limit ends issuance by itself. On a blank form Kynes starts with **24 hours** and **1** token. For a release window with a coordinator and two workers, you might allow three tokens until 08:00 and give each token a one-hour lifetime if that covers the work. That limits how many new threads can get authority and how long they can keep using it.

## Create and hand over a voucher

1. [Sign in and create your keypair](create-a-token.md#sign-in-and-create-your-keypair). Open **Vouchers** and choose **New voucher**. You can start from a [template](use-templates.md) in the form or choose **New voucher** on the template. Fill any blank grants. A voucher keeps the terms and limits you approve even if someone changes the template later.
2. Choose **Preview**. Review the grants, token lifetime and voucher limits. The preview shows an example token for `other:example`. Choose **Create voucher** when they are right.
3. Choose **Copy voucher** while the creation page is open. Paste the text into the intended thread's private prompt and ask it to pass the text on standard input to `kynes request --voucher-stdin` from a configured client. Include which grants and threads the work needs. Keep the text out of public chat, issue comments, logs and shell arguments. Clear it from your clipboard after the handoff.

Kynes shows the text only on creation. Closing the page, reloading or going back means you lose it. If the creation reply is lost, or you lose the text before handing it over, check **Vouchers** with **Show all vouchers** on. Find the voucher by its label and creation time, cancel it and create a replacement when needed. You can open a voucher later and choose **Save as template** to reuse its terms and limits. A fixed calendar deadline must be replaced with a duration or no time limit when saving the template.

![A voucher detail shows the approved terms, expiry and count limits, and the subject and state of each token it produced.](assets/voucher-detail.png)

## Follow uses and stop a voucher

**Vouchers** shows how much each live voucher has been used and how much time is left. Turn on **Show all vouchers** to also see used-up, expired and cancelled vouchers. Open one to see its terms and each token's subject and state. A use can be counted before there is a stored token to show, including after an interrupted signing.

Anyone with the text can use the remaining voucher from any configured client to get tokens on your authority, for any subject they name. If the text leaks, open the voucher and choose **Cancel voucher**. Then choose **Cancel and revoke** to stop it and revoke every token it produced, including any issued while the confirmation was open. The result shows the revoked tokens and their subjects. Choose **Cancel voucher only** when you want to stop future issuance and leave existing tokens working until they expire or are revoked. You can return to an ended voucher to revoke its tokens.

![Recording of an operator choosing limits, previewing and creating a voucher, opening its detail to review two issued tokens, then cancelling and revoking them. The one-time text is covered.](assets/voucher-workflow.gif)
