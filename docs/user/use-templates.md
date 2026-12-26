---
title: Keep templates for tokens
product: kynes
order: 7
---

Save what a token grants under a name, with what varies left blank, and start the next token from it. A template grants nothing by itself: every token made from it is previewed and signed as any other. You need to be [signed in](create-a-token.md#sign-in-and-create-your-keypair) to the Kynes web interface. You need a keypair only to sign.

## Create a template

Open **Templates** and click **New template**. To start from something you already filled in, use **Save as template**: on a token in **Tokens**, on the new-token form, on a request you are reviewing, or on a [voucher](use-vouchers.md).

1. **Name**: lower-case letters, digits and hyphens, such as `release`.
2. **Scope**: **Personal** for a template that only you can see, or **Team** for one that every operator can read, change and delete, and that the agents of every configured client can read. Do not put anything in a team template that they should not all know.
3. **Label**, **Operator choice**, **Grants** and **Directives**: as on [a token](create-a-token.md#create-a-token). Leave a grant's value empty when it varies, such as the repository to release: the form says that it is left blank, and whoever makes a token from the template has to give it. The operator choice stands for whoever signs.
4. **Time to live**: how long each token lasts, counted from when it is signed.
5. **Voucher limits**: optional. A token made from the template ignores them.

A personal template is written with your handle in front, such as `boblangley/release`, so it is told apart from a team template of the same name. The name and the scope stay as they are once the template is saved.

A token's subject is not part of a template. When you save a token that ends at a fixed date and time, the time to live starts out empty, because that time would have passed when the template is used: choose a duration or no expiry.

## Start a token from a template

Click **New token** on the template, or open the new-token form and choose it under **Start from a template**. It fills in everything but the subject. Give each value that was left blank, change whatever else you want, then preview and sign.

![The new-token form filled in from the team template release: the form names the template and its revision, the value of the release grant is an empty field that the template leaves to the operator, and the time to live is 8 hours from signing.](assets/new-token-from-template.png)

To start a voucher from the same terms, choose **New voucher** on the template, or choose the template on the voucher form. Its voucher limits, if set, fill in the form too. [Choose limits and create the voucher.](use-vouchers.md#choose-terms-and-limits)

The token holds a copy of what you signed. Changing or deleting the template later does not change it.

Agents can see the team's current revisions with `kynes templates` and [start a request from a template](request-a-token.md#start-from-a-template). The pending request keeps the terms and revision it was submitted with.

## Change a template

Open the template and click **Edit**. Saving adds a revision. Earlier revisions are kept, with who saved each and when, and every use of the template takes the newest one.

![The template release at revision 2, with what it holds, and a comparison of revisions 1 and 2 that shows a removed grant, an added one and a changed time to live.](assets/template-revisions.png)

- To see what changed, choose any two revisions under **Compare revisions**. A difference that the eye would miss, such as a space at the end of a grant's value, is marked with its code point: `U+0020` is a space.
- To go back to an earlier revision, click **Restore** beside it. The form opens with its content, which you can save as it is or change first, and shows above the save button what that changes in the current revision. This adds a revision too.

When someone else saved a revision while you were editing, yours is not saved yet. The form shows what they changed and what your version changes in that. Change your version, save it as the next revision, or click **Drop my changes**. When the template was deleted meanwhile, you can save what you wrote as a new one.

## Propose a template or revision

Export the team template you want to change, edit its terms in the JSON file, and submit the whole object. Keep its `id`, `name` and `revision` to propose a revision of that template.

```sh
kynes templates release --json > release.json
kynes request-template --file release.json --wait
```

Give the operator the review URL printed on standard error. Use `--file -` to read one JSON object from standard input. To propose a new template, supply its name and terms without an `id`. The proposed scope is team unless you use `--scope personal`. A blank grant value is `null`. If the revision you exported is no longer current, export it again and apply your edits to that revision.

After approval, the waiting command prints the approved team revision, including any changes the operator made. It prints an approval message alone for a personal template. If you submitted without `--wait` or stopped the command, run `kynes collect <request-id> --wait`. You can collect a template approval again after the template changes or is deleted.

## Review a template proposal

Open the review URL or choose the proposal in **Requests**. For a revision, the comparison shows what the proposed terms change in the current revision, and the page says if the agent read an earlier one. Review the proposed terms and edit any field you want to change.

Choose a destination before approving. **New template** lets you set the name and choose **Personal** or **Team**. You can also add a revision to a team template or one of your personal templates. A team approval shares what you save with the agent. A personal approval shares only the fact that you approved. **Deny request** closes the proposal without saving anything.

If the current revision was saved after the one on which your draft is based, look beside **Approve revision** for the changes your terms would undo and who saved them. If someone saves a revision while you review, Kynes refuses the first approval and keeps your draft. When approving would undo a change, you can edit the draft to keep it, choose **Keep these terms and accept the losses**, or load the newer revision into the editor. Loading replaces the draft terms and can be undone. The agent's proposal stays visible so you can apply their changes to the newer terms. Approval is blocked until the draft keeps the newer changes or you accept the listed losses. If the original template is deleted, choose a destination explicitly even when the same name becomes available again.

## Delete a template

Open the template, click **Delete** and confirm. The question says how many revisions there are and who saved the latest. This deletes them all, for a team template for every operator, and cannot be undone. Tokens and requests made from it stay as they are.
