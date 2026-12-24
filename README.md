# Molo Share

Share files with nearby devices from Windows, Android, or the Molo Share web app. The Windows and Android apps use Rust and Rune and serve the web app directly to nearby devices.

Download the Windows EXE and Android APK from [GitHub Releases](https://github.com/AmirMolotov/molo-share/releases/latest).

Choose **Settings → Appearance** to switch between Light and Dark. Each device remembers its selection.

## Control Windows from Android

1. Connect the PC and phone to the same local network. In Windows, open **Connect → Show Remote Control QR**.
2. In Android, open **Connect → Scan Remote Control QR** and scan the separate one-time code. The PC shares its desktop and accepts input until you end the session.
3. Use the display selector at the top to switch monitors. The phone follows the selected display’s portrait or landscape orientation. Pinch to zoom and pan with two fingers while zoomed. At **Fit**, move two fingers together to scroll Windows. Tap for a click, drag with one finger, or press the S Pen side button while hovering to right-click.
4. Open **Stream quality** for **Fast**, **Balanced**, or **Sharp**. Sharp captures up to 2560 pixels along the long edge of the display. Tap the keyboard icon to type or use your keyboard’s S Pen handwriting, then tap the send arrow. Use **Keys** for Windows navigation keys such as Escape, Tab, and Enter.

Remote Control uses an encrypted connection on TCP port 48733 and starts only after Windows shows the separate QR. Press **Stop Remote Control** in Windows or disconnect in Android to end it. Use this on your private network. Windows limits control to the regular desktop and can block input to elevated or protected windows.

If Wi-Fi briefly drops while Remote Control is open, Android tries to resume the current session. If the connection stays down, scan a new QR to reconnect.

If the session ends unexpectedly, tap **Copy diagnostics** on the Android Remote Control screen. After leaving that screen, use the copy icon on the **Connect → Remote Control** card. Windows has a copy icon on the same card. The reports include connection stages and error types. They omit pairing codes, network addresses, desktop images, and typed text.

## On your local network

1. Open Molo Share on Windows and choose a folder. The app remembers it and resumes sharing at launch. **Stop sharing** clears that preference.
2. Connect both devices to the same local network. In the Android app, select **Scan pairing QR** and scan the code on Windows. On other devices, scan with the device camera or open the copied link in a browser.
3. Open folder tiles or tap a photo or video thumbnail to open it in the Android app. Download is a separate action. APKs download as files and can be opened from Android’s Files app.
4. On Android, open **Send files** and select a file. On Windows, open **Inbox** to find it in `%LOCALAPPDATA%\Molo Share\Inbox`.

To share between phones, put both on the same Wi-Fi network or hotspot. On the host phone, open **Connect** and select **Share a file over Wi-Fi** or **Show pairing QR**. On the other phone, select **Scan pairing QR**. That phone can browse and download shared files or use **Send to connected device** in **Connect**. On the host phone, open **Connect → Inbox** to see received files.

To send between Windows PCs, open **Connect → Copy inbox link** on the receiving PC. On the sending PC, paste it into **Connect → Send to another PC**, then choose the file. The receiving PC shows progress in Activity and saves the file to its Molo Share inbox.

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

Keep the proxy on the private network. If using a local CA, the iPhone needs to [trust that CA certificate](https://support.apple.com/en-us/102390). Open the HTTPS app and add it to the Home Screen. In **Nearby**, use the Windows pairing QR or paste its link. The web app checks the same share through the HTTPS proxy.

- **Offline QR** uses the same QR format as Windows and Android. A browser sender shows a setup frame, then starts the loop when you tap **Start playback**. A browser receiver can start a Windows or Android sender and request missing parts when the repair endpoint is reachable through the app’s origin.
- **Browser to browser** uses **Create invite** on one device and **Scan invite** or **Use code** on the other. Return the answer to the first device. Either device can send files once connected on the same Wi‑Fi.
- iOS web apps have no access to Molo Share’s native Bluetooth transport. iOS controls fullscreen rotation and which media formats can play. When available, Home Screen notifications can open a completed file saved by the web app.

## Between phones over Bluetooth

1. Pair the phones in Android’s Bluetooth settings.
2. With Molo Share open on both phones, select **Connect → Bluetooth → Receive** on the receiving phone.
3. On the sending phone, select **Connect → Bluetooth → Send**, choose a file, and pick the receiving phone. The received file appears in **Connect → Inbox**.

## Without Wi-Fi

1. On Windows or Android, open **Connect → Offline QR** and select a file to send. The sender shows a stationary start QR and waits.
2. Select a playback speed from 1 to 60 fps. Playback defaults to 6 fps. Use a lower setting if the camera misses too many frames.
3. On the receiving Android phone, open the scanner from **Offline QR** and scan the start QR. On the same local network, the scan tells the sender to begin looping the file frames. Without a local connection, tap **Start playback** on the sender after scanning. Keep scanning until the file is verified, then choose **Save file**.
4. If both devices have a local connection, the receiving phone automatically requests missing frames after scanning for a short time. **Recover over Wi-Fi** requests them immediately. Keep the sender’s transfer open while recovery runs.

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
