---
title: Sign operators in with Pocket ID
product: kynes
order: 12
---

Register Kynes as an OpenID Connect client in [Pocket ID](https://pocket-id.org), and give each operator the `operator` claim that holds their handle. Kynes signs operators in with the authorization code flow and PKCE, as a confidential client, and knows each operator by that claim. A person without it cannot sign in.

The same steps work with any OpenID Connect provider that publishes discovery metadata and can add a claim to the ID token or the user-info response.

## Register the client

1. In Pocket ID, open **Administration → Clients** and click **Add client**.
2. Type `Kynes` as the **Name**, and leave **Client type** on **Confidential**.
3. Paste your service's public URL followed by `/auth/callback` into **Callback URL**, such as `https://kynes.example.com/auth/callback`.
4. Click **Create client**. Copy the **Client secret** first, because Pocket ID shows it only once, then copy the **Client ID**.
5. Kynes always sends PKCE, so turn on the client's **PKCE** switch; Pocket ID then refuses a sign-in without it.
6. Open the client's **Access** tab, tick the groups whose members may sign in to Kynes, and click **Save**. A new client lets no one in.

## Give operators the `operator` claim

Kynes reads the operator's handle from a custom claim, released with the `profile` scope that Kynes requests.

1. Open **Administration → Configuration → Features** and turn on **Custom claims** in the **Directory** card, if it is off.
2. Open the person under **Users** and go to the **Custom claims** tab.
3. Click **Add custom claim**, type `operator` as the **Key** and the person's handle as the **Value**, then **Save**.

A handle is lower-case letters, digits and hyphens, starting with a letter or digit, such as `boblangley`. It is the name the person's tokens carry, and agents see it in every token they verify. Kynes refuses a sign-in whose claim holds anything else.

A claim set on the person wins over a group's claim with the same key. Set `operator` on each person, not on a group: a group's claim would give every member the same handle.

## Configure Kynes

Pocket ID's issuer URL is its own address, the **Discovery URL** without `/.well-known/openid-configuration`. Save the client secret in a file the service can read, or in OpenBao, and set:

```yaml
oidc:
  issuer-url: https://id.example.com
  client-id: <client-id>
  client-secret:
    file: /run/secrets/kynes-oidc-client-secret
```

Replace `<client-id>` with the client id you copied. The claim is `operator` and the scopes are `openid` and `profile` unless you set `oidc.claim` and `oidc.scopes`; the [configuration reference](configuration.md) lists both.

## Check it

Restart the service, open its public URL and sign in. The web interface shows your handle. A person without the claim, or with a handle that is not valid, sees a page that says why they were refused.
