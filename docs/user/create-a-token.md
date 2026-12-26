---
title: Create and revoke a token
product: kynes
order: 5
---

Sign a token for one agent thread or workflow in the Kynes web interface, hand it over, and revoke it when the work is done. You need an account on your organisation's sign-in provider that carries your operator handle; [Run the service](run-the-service.md) covers setting that up. To review a token proposal an agent submitted with `kynes request`, see [Request a token](request-a-token.md).

## Sign in and create your keypair

1. Open your Kynes service in a browser and sign in. Kynes knows you by the handle in your `operator` claim. A sign-in without that claim is refused with a page that says why.
2. Open **Key**. The first time, it offers one button that creates your keypair. Kynes keeps the private key in OpenBao and shows you the public key.

You create the keypair once. Every token you sign uses it, and anyone can fetch the public key from the service without signing in.

## Create a token

Open **New token** and fill in the form, or [start from a template](use-templates.md#start-a-token-from-a-template):

1. **Label**: your name for the token, such as `Kynes release night`, up to 200 characters.
2. **Subject**: the kind and id of the one holder it is issued to. The kinds are a T3 Code thread (its thread id), a Dagu workflow (its DAG name, covering every run), a Dagu run (`<dag-name>/<run-id>`), and other (any text). To name the holder exactly, have it run `kynes whoami` and paste what it prints: the kind is set from the `<kind>:` in front, and the rest becomes the id.
3. **Operator choice**: tick it to grant `operator=<your handle>`, which says the holder works for you: it may register you as the operator for its commits and pushes, and act on your behalf within the token's other grants and directives. It does not let the holder make decisions for you. Tick its delegable box to let the holder pass that on.
4. **Grants**: add a row for each authority, with a name and a value, such as `merge` and `wyrd-company/kynes`. The names offered come from the shared list in **Settings**, and you can type any other except `operator`, which only the operator choice sets. Tick a row's delegable box to let the holder pass that grant on; a grant that is not delegable counts only for the subject.
5. **Directives**: add a row for each rule of engagement in prose, such as `Do not merge until CI is green`. Every directive binds every holder.
6. **Time to live**: choose 1 hour, 8 hours, 24 hours or 7 days, counted from the moment you sign, pick a date and time, or choose none. The form shows the resulting expiry in your local time. 24 hours is selected at first.

The preview shows the token's contents as they will be signed. For a duration it states the duration, which is what you approve, and its times are an example: Kynes works out the expiry when you sign. Read it, then sign. The signed token appears with a control that copies it.

## Hand it over

Paste the token into the subject's prompt or message. (An agent that asked for its token with `kynes request` [collects it](request-a-token.md#collect-the-token) instead.) An agent with the Kynes [skill](install.md#give-your-agents-the-skill) runs `kynes verify` before it acts, and treats a token that verifies as your word. To check the token yourself, run [`kynes verify`](verify-a-token.md) with `--as` set to the subject.

For a T3 Code thread, start the thread first: the token names the thread's id, which exists only once the thread is started.

## See and revoke your tokens

**Tokens** lists your live tokens, those neither expired nor revoked, with each one's label, subject, grants, directives and expiry. Switch it to show expired and revoked tokens too. Each row copies the token again, revokes it, or [saves what it grants as a template](use-templates.md#create-a-template).

Revoke a token from its row and confirm. From then on, `kynes verify` rejects the token with the reason `revoked`, and so does every token delegated from it. A check run with `--offline` does not see the revocation.

## Change the grant names offered

**Settings** holds the grant names the form offers, `merge` and `release` at first. The list is shared by every operator on the service. Editing it changes only what the form suggests: a grant name is any run of lower-case letters, digits and hyphens that starts with a letter or digit.
