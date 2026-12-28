# Molo Share

Share files with nearby devices from Windows, Android, or the Molo Share web app. The Windows and Android apps use Rust and Rune and serve the web app directly to nearby devices.

Download the Windows EXE and Android APK from [GitHub Releases](https://github.com/AmirMolotov/molo-share/releases/latest).

Choose **Settings → Appearance** to switch between Light and Dark. Each device remembers its selection.

## Control Windows from another PC

1. Run the updated Molo Share on both PCs and connect them to the same local network.
2. On the PC you want to control, open **Connect → Generate QR → Remote Control** and select **Create code**.
3. On the controlling PC, scan the QR with **Connect → Scan QR** or open the displayed Remote Control link. Choose **Open Remote Control** to continue in Molo Share. Run the updated Windows app once to register its link handler.
4. With the viewer focused, use your keyboard and mouse as usual. The Windows key opens Start on the remote PC, and shortcuts such as **Win+E** and **Alt+Tab** run there. Use **Next display** to cycle through the host’s monitors.
5. Select **Disconnect** in the viewer or **Stop Remote Control** on the host to end the session.

## Control Windows from Android

1. Connect the PC and phone to the same local network. In Windows, open **Connect → Generate QR → Remote Control** and select **Create code**.
2. In Android, scan the QR with **Connect → Scan QR** or open the displayed Remote Control link. Tap **Open Remote Control**. The PC shares its desktop and accepts input until you end the session.
3. Use the display selector at the top to switch monitors. The phone follows the selected display’s portrait or landscape orientation. Pinch to zoom and pan with two fingers while zoomed. At **Fit**, move two fingers together to scroll Windows. Tap for a click, drag with one finger, or press the S Pen side button while hovering to right-click.
4. Open **Stream quality** for **Fast**, **Balanced**, or **Sharp**. Sharp captures up to 2560 pixels along the long edge of the display. Tap the keyboard icon to type or use your keyboard’s S Pen handwriting, then tap the send arrow. Use **Keys** for Windows navigation keys such as Escape, Tab, and Enter.

Remote Control uses an encrypted connection on TCP port 48733 and a one-time invitation created on the host. Press **Stop Remote Control** in Windows or disconnect in Android to end it. Use this on your private network. Windows limits control to the regular desktop and can block input to elevated or protected windows.

The Windows and browser viewers target 60 FPS during motion. Android targets about 60 FPS in Fast and Balanced modes. Sharp prioritizes detail. Actual frame rates depend on capture speed, network bandwidth and the viewing device. When the desktop stays still, viewers check less often and the host skips unchanged images.

If Wi-Fi briefly drops while Remote Control is open, Android tries to resume the current session. If the connection stays down, scan a new QR to reconnect.

If the session ends unexpectedly, tap **Copy diagnostics** on the Android Remote Control screen. After leaving that screen, use **Copy Remote Control diagnostics** in **Settings**. On Windows, use the copy icon on the Remote Control card. The reports include connection stages and error types. They omit pairing codes, network addresses, desktop images, and typed text.

## On your local network

1. On Windows, open **Connect → Start party**. You can choose a folder from **Files** if you also want people to browse it.
2. The host can find the eight-character join code and the address to type in a browser on **Connect**. The address uses the host's network address followed by `/j/` and the join code. Guests on the same Wi-Fi or hotspot can also use **Connect → Scan QR** and choose **Join party**. Use **Disconnect** in the top bar to end your hosted party or leave a party you joined.
3. Open folder tiles or tap a photo or video thumbnail to open it in the Android app. Download is a separate action. APKs download as files and can be opened from Android’s Files app.
   In the Android app or browser, use the download icon on a folder tile to save it as a ZIP. The download icon beside the folder title saves the current folder, including the shared root.
4. Open **Workspaces** to share with the party or send to a specific connected device. On Windows, **Files → Shared and received files** shows files shared with the party and copies saved in `%LOCALAPPDATA%\Molo Share\Inbox`.

To find an active Molo Share session, use **Connect → Scan network** on Windows or **Connect → Find nearby host** on Android. Select the Windows PC or Android phone by its network address, then enter the eight-character **Join code** shown on the sharing device. Either uppercase or lowercase works. Windows opens the share in your browser. The code changes when the host stops and starts sharing again. Discovery uses UDP port 48732.

To share from Android, open **Host → Start hosting** and use **Add a file**. On a desktop without a camera, paste the full **Copy invite link** address into a browser. The phone can use Wi-Fi while the desktop uses Ethernet if the networks can reach each other. Guest Wi-Fi and client isolation can block that connection. Select **End hosting** to close the share. Files guests send appear in the phone’s **Inbox**.

To share a file from Android, use **Connect → Scan QR**, join the Windows party, then tap **Share a file**. Connected devices can find it under **Shared**.

## Workspaces and relay

Open **Connect → Workspaces** on a Windows host or **Host → Workspaces** on an Android host. Guests can open **Shared and direct files** from the **Files** screen in the browser or Android app.

- **Shared** makes a file available to the party. Each connected device chooses which files to save.
- **Direct** sends a file to one connected device. The recipient can save it from their direct workspace. The host can receive files while the party is running, even with its workspace closed. The device list shows who is connected, which files they shared, and the last measured upload rate.
- **View file** on a direct-file notification opens the matching entry in **Direct**. Android and browsers can also show system notifications when permission is enabled and the device is connected to the party.
- The **Relay graph** shows groups, devices, and LAN links. A host can link multiple reachable groups using their party invites. For transfers in both directions, each host adds the other group’s invite. Select a device in the graph to choose its route in **Direct**. A transfer can cross up to three relay links. Each link shows the rate measured on its last transfer.

Workspace files are held for the life of the sharing party. Save copies you want to keep before the host ends the party.

To send between Windows PCs, join the same sharing party. Open **Workspaces → Direct**, select the receiving device, and choose a file.

In the Android video player, double-tap the right or left half to jump forward or backward 10 seconds. Quick follow-up taps add 12, 15, 18, then 20 seconds per tap. Tap once to show the playback controls. Fullscreen follows the video orientation.

The Windows app uses IPv4 and HTTP on TCP port 48732. Use a trusted private network. **Connect** shows active phones and browsers. The phone refreshes the folder it is viewing and opens the new root if you change the shared folder directly. **Stop sharing** ends that pairing. If Windows Firewall prompts, allow access on private networks. Video playback uses the device’s supported formats and codecs. Uploads and downloads are streamed and are limited by available storage and the filesystem.

The Activity panel stays visible while you browse. It shows the latest received or downloaded file and the progress of incoming transfers. Progress uses bytes received, bytes remaining when the sender provides a total, and average bytes per second. On Android, allow download notifications when prompted. Tap a completed download in Activity, Inbox, or the notification to open it. The file grid and inbox scroll independently of Activity.

## On iPhone and iPad

1. Connect the phone and PC to the same local network. Scan the Windows pairing QR using the iPhone Camera app and open it in Safari.
2. Tap **Send files** to upload files to the Windows inbox. The web app also accepts the inbox link from **Windows → Connect → Copy inbox link** when the PC is receiving without sharing a folder.
3. Use **Safari → Share → Add to Home Screen** to keep Molo Share on the Home Screen. If the installed app asks for a connection, paste a current pairing link in **Nearby**.

The web app browses the same folders, shows thumbnail covers, streams browser-supported videos, opens photo galleries, downloads files, and follows folder changes while paired. Safari handles downloads on ordinary LAN HTTP. With trusted HTTPS, the web app stores transfers locally as they arrive, displays progress in bytes, and offers **Save** and **Open** in Activity. Browser storage and the device’s free space determine available capacity.

### Trusted HTTPS for live QR and offline use

Live camera scanning and the installable app’s offline cache require a trusted HTTPS origin. A local HTTPS reverse proxy can serve the same app at `https://<PC address>/app/` by forwarding to `127.0.0.1:48732` on the PC. Use a certificate trusted by the iPhone for the address you open. For example, with [Caddy](https://caddyserver.com/docs/automatic-https#local-https) and a trusted local CA, replace the example IP with the PC’s LAN address:

```caddyfile
https://192.168.1.100 {
    tls internal
    @lan remote_ip private_ranges
    handle @lan {
        reverse_proxy 127.0.0.1:48732
    }
    respond 403
}
```

Keep the proxy on the private network. If using a local CA, the iPhone needs to [trust that CA certificate](https://support.apple.com/en-us/102390). Open the HTTPS app and add it to the Home Screen. Use **Scan QR** for the Windows pairing code or paste its link in **Nearby**. The web app checks the same share through the HTTPS proxy.

### Control a Windows PC from a browser

On the Windows PC you want to control, open **Connect → Generate QR → Remote Control** and create a code. Open its invite on another device. With the trusted HTTPS proxy above, choose **Open trusted HTTPS link**, then **Control in browser**. If the proxy uses a custom address, open that HTTPS address and use **Scan QR** there. On a second Windows PC running Molo Share, you can instead choose **Use this PC’s Molo Share**, then **Control in browser** to use a standard browser through the local app.

Click or tap the Windows preview to send mouse and keyboard input. Use the display selector if the PC has multiple monitors. Either side can end the session with **Disconnect**.

- For an offline transfer, open **Generate QR** and choose a file under **Send by camera**. The browser shows a setup frame, then starts the loop when you tap **Start playback**. A browser receiver can start a Windows or Android sender and request missing parts when the repair endpoint is reachable through the app’s origin.
- For a direct browser connection, use **Generate QR → Create invite** on one device and **Scan QR** or **Use code** on the other. Return the answer to the first device. Either device can send files once connected on the same Wi‑Fi.
- iOS web apps have no access to Molo Share’s native Bluetooth transport. iOS controls fullscreen rotation and which media formats can play. When available, Home Screen notifications can open a completed file saved by the web app.

## Between phones over Bluetooth

1. Pair the phones in Android’s Bluetooth settings.
2. On the receiving phone, select **Host → Receive via Bluetooth**.
3. On the sending phone, select **Connect → Send via Bluetooth**, choose a file, and pick the receiving phone. The received file appears in **Inbox**.

To send from A to C through B, pair A with B and B with C in Android’s Bluetooth settings. On each phone, open **Settings → Bluetooth relay**.

1. On C, choose **Receive through a relay**.
2. On B, choose **Relay for other phones**.
3. On A, choose **Send through a relay**, pick a file, and select C when it appears.

Keep the relay screens open until the transfer finishes. A route can use up to three relay phones. Files pass through the relay phones and are saved to the receiving phone’s inbox. Enable relaying with phones you trust.

## Without Wi-Fi

1. On Windows, open **Connect → Generate QR → Offline file**. On Android, open **Host → Send offline**. Select a file to show the start QR.
2. Select a playback speed from 1 to 60 fps. Playback defaults to 6 fps. Use a lower setting if the camera misses too many frames.
3. On the receiving phone or PC, open **Connect → Scan QR**. On Windows, choose a webcam from the popup to open the scanner. Scan the start QR or point the camera at an offline transfer that is already playing. Choose **Receive file**, start playback on the sender if prompted, and keep the camera pointed at the looping QR until the file is verified. Save the verified file from the scanner’s Activity panel on Windows or from the receive screen on Android.
4. On Android, the scan can start playback and recover missing frames if both devices are on the same local network. **Recover over Wi-Fi** requests them immediately. Keep the sender’s transfer open while recovery runs.

Offline QR uses disk-backed chunks with no app-imposed file-size cap. Android needs temporary storage for the received file until you save it.

Before selecting a file, choose 240, 480, or 600 bytes per QR data frame. The default is 480 bytes. Use 240 bytes for older Molo Share versions or if the camera misses denser codes. At 60 fps, the 600-byte setting carries an estimated 32,000 B/s before camera losses. The receiving phone shows bytes received and the average rate during the scan.

## Build on Windows

Use Rust stable with the x64 MSVC target. Run `cargo build --locked --release -p molo-share --bin molo-share`. The app is in `target/release/molo-share.exe`.

To package Android, install JDK 17, [Gradle 8.13](https://docs.gradle.org/8.13/userguide/installation.html), Android SDK Platform 36, Build Tools 35.0.0, and Android NDK r28 or newer. Set `JAVA_HOME` and `ANDROID_HOME`, then run:

```powershell
rustup target add aarch64-linux-android x86_64-linux-android
.\build-android.ps1
```

The script writes `dist/Molo-Share-Android.apk`, a debug-signed APK for Android 8 or later on ARM64 and x86-64. Pass `-Abi arm64-v8a` to build only for ARM64 phones.

Run `cargo test --locked -p molo-share-core` to verify LAN requests and QR reconstruction.
