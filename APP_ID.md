# Getting Modeam its Microsoft app ID

Two parts: register the app with Microsoft, then ask Minecraft to approve it.
The form says submissions are **reviewed weekly**, and sending it twice doesn't speed it up.

## 1. Register the app

0. If Microsoft says *"The ability to create applications outside of a directory has been
   deprecated"*, your account needs a directory first. Signing up for Azure gives you one:
   - **With a school or university email:** Azure for Students,
     <https://azure.microsoft.com/free/students>. Reportedly needs no card.
   - **Otherwise:** the free account, <https://azure.microsoft.com/free>. It needs a phone number
     and a credit or debit card, not prepaid or virtual. Microsoft says it may hold about $1 for
     a moment and doesn't charge unless you move to pay-as-you-go. Don't create any paid
     services; registering an app isn't one.
1. Sign in at <https://entra.microsoft.com> with that same account.
2. Go to **Entra ID > App registrations > New registration**.
3. Name: `Modeam`
4. Supported account types: **Personal accounts only**.
5. Leave the redirect URI empty and press **Register**.
6. On the Overview page, copy these two:
   - **Application (client) ID**
   - **Directory (tenant) ID**
7. Open **Authentication > Add a platform > Mobile and desktop applications**.
   Under custom redirect URIs, enter `http://localhost` and press **Configure**.
8. Still in Authentication, under advanced settings, set **Allow public client flows** to
   **Yes** and save. The QR code sign-in needs this.

Don't make a client secret. Modeam doesn't use one.

## 2. Ask for approval

Form: <https://aka.ms/mce-reviewappid>

| # | Question | Answer |
|---|---|---|
| 1 | I have read the EULA and Usage Guidelines | Read them, then **Yes** (<http://aka.ms/mcusageguidelines>) |
| 2 | Contact information | The same email as the account you registered with; they check it |
| 3 | Type of request | **New AppID for Approval** |
| 4 | Application name | `Modeam` |
| 5 | Application ID | The client ID from step 6 |
| 6 | Tenant ID | The tenant ID from step 6 |
| 7 | Associated website or domain | A public page about Modeam, such as a GitHub page |
| 8 | Justification | Below |
| 9 | Anything else | Below |

**Justification**

> Modeam is a free, non-commercial launcher for Minecraft: Java Edition, made for Linux
> handhelds such as the Steam Deck and Lenovo Legion Go S. It can be used entirely with a
> controller, which existing launchers handle poorly. It needs the XboxLive.signin scope and the
> Minecraft services API so players can sign in with their own Microsoft account, to confirm
> they own Minecraft: Java Edition, and to get their profile and the token used to start the
> game. Players must sign in and own the game before they can play.

**Anything else**

> Sign-in uses Microsoft's own pages only (authorization code with PKCE in the system browser,
> or device code). Modeam never sees passwords and has no server: tokens stay on the player's
> device, readable only by them. Game files are downloaded from Mojang's servers and are never
> redistributed.

## 3. Switch it on

Put the client ID in the file `CLIENT_ID` in this folder and rebuild. It isn't a secret.
From then on Modeam asks players to sign in before playing. Until Minecraft approves the ID,
signing in ends with "Minecraft hasn't approved this copy of Modeam yet".
