title: Watch away from home
summary: Let paired phones watch from anywhere, and on the television where they are, encrypted by the server itself.
---
Out of the box only the home network gets in. Every connection is sorted by the address it comes from: the private ranges (`192.168.x.x`, `10.x.x.x` and the rest) are home, everything else is outside. Two switches under **Settings → Access** decide what each side may do.

| Switch | Choices |
|---|---|
| From outside the home network | **Refuse** (as installed), **Paired devices**, or **Sign in** |
| On the home network | **Open** (as installed), **Watch freely** (changes need an admin), or **Sign in** |

## Phones and tablets

1. Pair the app at home. It happens by itself the first time the app opens there, and the app learns how to reach home and the fingerprint of the server's own certificate.
2. Set **From outside the home network** to **Paired devices**.
3. Forward the server's port (8321) on your router, then under **Settings → Access → Reaching home from outside** give the home's address: type it, or press **Look up**. If your router has UPnP, the server can instead ask the router for the address and keep it up to date, and forward the port itself.
4. Allow each app under **Settings → Phones and other devices**. The first app paired may go out at once; every other one waits for one tap from you.

Away from home the app connects with HTTPS and trusts exactly the certificate it saw at home. No certificate authority is involved and nothing on the internet is asked. The same list shows each app, where it was last seen from, and what it watched; unpairing one cuts it off at once.

## On a television where you are

Away from home, the TV button on a film's page lists the televisions with Google Cast on the Wi-Fi your phone is on: a hotel room's, a friend's. The phone plays the film there itself. It fetches the film from home over its own encrypted connection and passes it on to the television, answering only that television and only for that film. Nothing more has to be set up for it than the steps above.

The same happens with the phone on a VPN into home, and at home for a television on a network the server does not see. Which way a film goes is decided for each television, with no setting: one the server reaches, the server plays on; any other, the phone drives.

- The phone stays with the television, as the film comes through it. On Android it keeps going with the screen off, with pause and stop in its notification. On an iPhone, Kinoteka stays open while the film plays, and its screen goes dark after half a minute. If the iPhone locks anyway, the television plays what it already has and then stops; open Kinoteka and the film goes on from there.
- The film comes out of your home's upload, so a slow upload can make a large film stop to load.
- Phone and television have to see each other on the Wi-Fi. Many hotel networks keep guests' devices apart, and then no television shows up.

## A browser from outside

A browser does not know the server's own certificate, so pick one of these:

- **A VPN** into the home network (WireGuard, Tailscale). Nothing is exposed. Add the VPN's range so its clients count as home: `--home-nets +100.64.0.0/10` for Tailscale.
- **A reverse proxy with HTTPS** in front (Caddy, nginx, Traefik). List it with `--trusted-proxies`, switch the outside to **Sign in**, and consider **Watch freely** at home so only admins can add accounts.

## Accounts

Accounts are admins (everything) or viewers (browse and play). The first account is an admin. If you forget a password, the server's own command line always gets you back in:

```sh
sudo kinoteka user passwd roma
docker exec -it kinoteka kinoteka user passwd roma
```
