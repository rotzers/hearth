#!/usr/bin/env python3
"""Patch the platform folders that `flutter create` generates. Safe to run repeatedly.

Android: foreground media service, media buttons, Android Auto, storage permissions,
         minSdk 26 (AAudio), Rust init hook.
iOS:     background audio, Files-app sharing so users can copy music into the app.
macOS:   user-selected folder access, network (opt-in lyrics), audio output.
"""

import pathlib
import re
import sys

APP = pathlib.Path(__file__).resolve().parent.parent / "app"
PACKAGE = "dev.waveline.waveline"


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

class MainActivity : AudioServiceActivity() {{
    override fun onCreate(savedInstanceState: Bundle?) {{
        RustInit.load(applicationContext)
        super.onCreate(savedInstanceState)
    }}
}}
"""
        )
        (kotlin_dir / "RustInit.kt").write_text(
            f"""package {PACKAGE}

import android.content.Context

/** Hands the JavaVM and app context to the Rust audio engine (see app/rust/src/android.rs). */
object RustInit {{
    private var loaded = false

    @JvmStatic
    external fun init(context: Context)

    fun load(context: Context) {{
        if (loaded) return
        System.loadLibrary("rust_lib_waveline")
        init(context)
        loaded = true
    }}
}}
"""
        )
        print(f"  wrote:   MainActivity.kt, RustInit.kt")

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
        return s

    patch(APP / "ios/Runner/Info.plist", info)


def macos() -> None:
    print("macOS")

    def ent(s: str) -> str:
        s = plist_add(s, "com.apple.security.files.user-selected.read-write", "<true/>")
        s = plist_add(s, "com.apple.security.files.bookmarks.app-scope", "<true/>")
        s = plist_add(s, "com.apple.security.network.client", "<true/>")
        return s

    patch(APP / "macos/Runner/DebugProfile.entitlements", ent)
    patch(APP / "macos/Runner/Release.entitlements", ent)


if __name__ == "__main__":
    if not (APP / "pubspec.yaml").exists():
        sys.exit(f"app not found at {APP}")
    android()
    ios()
    macos()
    print("Done.")
