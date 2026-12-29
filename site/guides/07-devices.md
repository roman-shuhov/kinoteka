title: Phones and televisions
summary: The web client on every screen, apps that pair by themselves, and films sent to a Chromecast or Google TV.
---
## In a browser

The web client is built into the server: open `http://<server>:8321` on a computer, a phone or a TV's browser.

- **Phones:** add it to the home screen and it opens like an app.
- **TVs:** everything works with a remote's arrow keys. `?tv=1` at the end of the address switches to a larger layout for the sofa.

## Apps

The app for iPhone and iPad is on the [App Store](https://apps.apple.com/app/kinoteka/id6846684048), the app for Fire TV is on the [Amazon Appstore](https://www.amazon.com/gp/mas/dl/android?p=group.termit.kinoteka), and the app for Meta Quest is on the [Meta Horizon Store](https://www.meta.com/experiences/kinoteka/1548533121673343/). The apps for Android phones, tablets and TVs, Roku, Mac, Windows and Linux are coming soon. They find the server on the home network by themselves and pair the first time they open there: nobody types an address or a password. The Quest app finds it the same way and shows the web client on a panel as large as you like.

Where an app cannot see the server (on another network at home, say), type the few letters the server shows under **Settings → Phones and other devices**: `xu` stands for 192.168.2.10. The QR code there opens the web client on a phone.

## On a television

The TV button on a film's page plays it on a Chromecast or a television with Google Cast. The server plays on the television itself, so any phone can be the remote, and the film keeps playing when the phone sleeps. In Safari, AirPlay sends the film to an Apple TV.

The remote says how the film travels: the picture that goes out and what the whole film comes to in it ("about" so much, for a film that is converted), how fast and how much so far, and how far away the television and the server are. **Quality** on it hands the television the film again, converted down, from where it was; pick a lower one when the film stops to load.

**Televisions on another network.** If your televisions sit on a separate network for smart devices, the server will not see them by itself. Either turn on your router's mDNS reflector (UniFi calls it *Multicast DNS*), or add each television by its IP address under **Settings → Televisions**. Then let both directions through the firewall between the two networks:

| From | To | Port |
|---|---|---|
| The Kinoteka server | The television | TCP 8009 |
| The television | The Kinoteka server | TCP 8321 |

The second rule matters: the television opens its own connection to fetch the film, so allowing only the replies to the server's connections is not enough. If a television shows the film's name but never starts it, this rule is the one missing.
