#!/usr/bin/env python3
"""Patch the platform folders that `flutter create` generates. Safe to run repeatedly.

Android: foreground media service, media buttons, Android Auto, storage permissions,
         minSdk 26 (AAudio), Rust init hook.
         Now-playing home-screen widget (app/native/android).
iOS:     background audio, Files-app sharing so users can copy music into the app; stages the
         WidgetKit extension sources (app/native/ios). Adding the extension target is a
         one-time step in Xcode: see docs/WIDGETS.md.
macOS:   user-selected folder access, network client (opt-in lyrics) and server (LAN remote).
Windows: shorter Rust build folder, to stay under the 260-character path limit.
"""

import pathlib
import re
import shutil
import sys

APP = pathlib.Path(__file__).resolve().parent.parent / "app"
NATIVE = APP / "native"
PACKAGE = "io.github.rotzers.hearth"


def patch(path: pathlib.Path, fn) -> None:
    if not path.exists():
        print(f"  skip (missing): {path.relative_to(APP)}")
        return
    old = path.read_text()
    new = fn(old)
    if new != old:
        path.write_text(new)
        print(f"  patched: {path.relative_to(APP)}")
    else:
        print(f"  ok:      {path.relative_to(APP)}")


def android() -> None:
    print("Android")
    res = APP / "android/app/src/main"

    def manifest(s: str) -> str:
        perms = [
            "android.permission.WAKE_LOCK",
            "android.permission.FOREGROUND_SERVICE",
            "android.permission.FOREGROUND_SERVICE_MEDIA_PLAYBACK",
            "android.permission.READ_MEDIA_AUDIO",
            "android.permission.POST_NOTIFICATIONS",
            "android.permission.SYSTEM_ALERT_WINDOW",
            # Release builds get no network access by default: needed for opt-in online lyrics
            # and the LAN remote.
            "android.permission.INTERNET",
        ]
        for p in perms:
            if p not in s:
                s = s.replace("<application", f'<uses-permission android:name="{p}"/>\n    <application', 1)
        if "READ_EXTERNAL_STORAGE" not in s:
            s = s.replace(
                "<application",
                '<uses-permission android:name="android.permission.READ_EXTERNAL_STORAGE" android:maxSdkVersion="32"/>\n    <application',
                1,
            )
        if "com.ryanheise.audioservice.AudioService" not in s:
            block = """
        <service android:name="com.ryanheise.audioservice.AudioService"
            android:foregroundServiceType="mediaPlayback"
            android:exported="true">
            <intent-filter>
                <action android:name="android.media.browse.MediaBrowserService" />
            </intent-filter>
        </service>
        <receiver android:name="com.ryanheise.audioservice.MediaButtonReceiver"
            android:exported="true">
            <intent-filter>
                <action android:name="android.intent.action.MEDIA_BUTTON" />
            </intent-filter>
        </receiver>
        <meta-data android:name="com.google.android.gms.car.application"
            android:resource="@xml/automotive_app_desc"/>
"""
            s = s.replace("</application>", block + "    </application>", 1)
        if ".NowPlayingWidget" not in s:
            widget = """
        <receiver android:name=".NowPlayingWidget"
            android:exported="true"
            android:label="Now playing">
            <intent-filter>
                <action android:name="android.appwidget.action.APPWIDGET_UPDATE" />
            </intent-filter>
            <meta-data android:name="android.appwidget.provider"
                android:resource="@xml/widget_now_playing_info" />
        </receiver>
"""
            s = s.replace("</application>", widget + "    </application>", 1)
        return s

    patch(res / "AndroidManifest.xml", manifest)

    xml = res / "res/xml/automotive_app_desc.xml"
    if not xml.exists() and res.exists():
        xml.parent.mkdir(parents=True, exist_ok=True)
        xml.write_text('<automotiveApp>\n    <uses name="media"/>\n</automotiveApp>\n')
        print(f"  created: {xml.relative_to(APP)}")

    kotlin_dir = res / "kotlin" / PACKAGE.replace(".", "/")
    if kotlin_dir.exists():
        (kotlin_dir / "MainActivity.kt").write_text(
            f"""package {PACKAGE}

import android.os.Bundle
import com.ryanheise.audioservice.AudioServiceActivity
import hearth.rust.RustInit
import io.flutter.embedding.engine.FlutterEngine

class MainActivity : AudioServiceActivity() {{
    override fun onCreate(savedInstanceState: Bundle?) {{
        RustInit.load(applicationContext)
        super.onCreate(savedInstanceState)
    }}

    override fun configureFlutterEngine(flutterEngine: FlutterEngine) {{
        super.configureFlutterEngine(flutterEngine)
        FloatingLyrics.register(flutterEngine, applicationContext)
    }}
}}
"""
        )
        # RustInit lives in a fixed package, not the app's: its JNI symbol in
        # app/rust/src/android.rs (Java_hearth_rust_RustInit_init) then never depends on the app id.
        rust_dir = res / "kotlin" / "hearth" / "rust"
        rust_dir.mkdir(parents=True, exist_ok=True)
        (kotlin_dir / "RustInit.kt").unlink(missing_ok=True)
        (rust_dir / "RustInit.kt").write_text(
            f"""package hearth.rust

import android.content.Context

/** Hands the JavaVM and app context to the Rust audio engine (see app/rust/src/android.rs). */
object RustInit {{
    private var loaded = false

    @JvmStatic
    external fun init(context: Context)

    fun load(context: Context) {{
        if (loaded) return
        System.loadLibrary("rust_lib_hearth")
        init(context)
        loaded = true
    }}
}}
"""
        )
        print(f"  wrote:   MainActivity.kt, RustInit.kt")
        for src in (NATIVE / "android/kotlin").glob("*.kt"):
            shutil.copyfile(src, kotlin_dir / src.name)
            print(f"  copied:  {src.name}")

    if res.exists():
        for src in (NATIVE / "android/res").rglob("*.xml"):
            dest = res / "res" / src.relative_to(NATIVE / "android/res")
            dest.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(src, dest)
        print("  copied:  widget resources")

    def min_sdk(s: str) -> str:
        return re.sub(r"minSdk\s*=\s*flutter\.minSdkVersion", "minSdk = 26", s)

    patch(APP / "android/app/build.gradle.kts", min_sdk)
    patch(APP / "android/app/build.gradle", lambda s: re.sub(r"minSdkVersion\s+flutter\.minSdkVersion", "minSdkVersion 26", s))


def plist_add(s: str, key: str, value_xml: str) -> str:
    if f"<key>{key}</key>" in s:
        return s
    return s.replace("</dict>\n</plist>", f"\t<key>{key}</key>\n\t{value_xml}\n</dict>\n</plist>", 1)


def ios() -> None:
    print("iOS")

    def info(s: str) -> str:
        s = plist_add(s, "UIBackgroundModes", "<array>\n\t\t<string>audio</string>\n\t</array>")
        s = plist_add(s, "UIFileSharingEnabled", "<true/>")
        s = plist_add(s, "LSSupportsOpeningDocumentsInPlace", "<true/>")
        s = plist_add(
            s,
            "NSLocalNetworkUsageDescription",
            "<string>Lets you control playback from a browser on your Wi-Fi when you turn on Remote control.</string>",
        )
        return s

    patch(APP / "ios/Runner/Info.plist", info)

    # Widget sources, ready to add to targets in Xcode (docs/WIDGETS.md).
    ios_dir = APP / "ios"
    if ios_dir.exists():
        dest = ios_dir / "NowPlayingWidget"
        dest.mkdir(exist_ok=True)
        for src in (NATIVE / "ios/NowPlayingWidget").glob("*.swift"):
            shutil.copyfile(src, dest / src.name)
        shutil.copyfile(NATIVE / "ios/TransportIntent.swift", dest / "TransportIntent.swift")
        print("  copied:  ios/NowPlayingWidget/*.swift (add the target in Xcode, see docs/WIDGETS.md)")


def macos() -> None:
    print("macOS")

    def ent(s: str) -> str:
        s = plist_add(s, "com.apple.security.files.user-selected.read-write", "<true/>")
        s = plist_add(s, "com.apple.security.files.bookmarks.app-scope", "<true/>")
        s = plist_add(s, "com.apple.security.network.client", "<true/>")
        # LAN remote (off unless the user starts it).
        s = plist_add(s, "com.apple.security.network.server", "<true/>")
        return s

    patch(APP / "macos/Runner/DebugProfile.entitlements", ent)
    patch(APP / "macos/Runner/Release.entitlements", ent)


def windows() -> None:
    print("Windows")

    def cargokit(s: str) -> str:
        # Cargokit's default folder (plugins/rust_lib_hearth/cargokit_build) is nested so deeply
        # that libopus's CMake checks pass 260 characters and MSBuild fails with MSB6003.
        default = '    set(CARGOKIT_TEMP_DIR "${CMAKE_CURRENT_BINARY_DIR}/cargokit_build")\n'
        short = '    if (WIN32)\n        set(CARGOKIT_TEMP_DIR "${CMAKE_BINARY_DIR}/ck")\n    endif()\n'
        if short in s:
            return s
        if default not in s:
            sys.exit("cargokit.cmake has changed: update windows() in platform_setup.py")
        return s.replace(default, default + short, 1)

    patch(APP / "rust_builder/cargokit/cmake/cargokit.cmake", cargokit)


if __name__ == "__main__":
    if not (APP / "pubspec.yaml").exists():
        sys.exit(f"app not found at {APP}")
    android()
    ios()
    macos()
    windows()
    print("Done.")
