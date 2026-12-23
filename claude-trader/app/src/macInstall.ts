// Plain steps for installing and opening the app on a Mac. Shown in Settings > About and updates.
export const RELEASES_URL = "https://github.com/Drewzyy/DIEUAL-1/releases/latest";

export const MAC_INSTALL_STEPS: string[] = [
  "On your Mac, press Open the newest release below. Under Assets, download the file that ends in .dmg (Claude-Trader_..._universal.dmg). It works on every Mac, Apple chip or Intel.",
  "Open the .dmg and drag Claude Trader onto the Applications folder.",
  "Open Claude Trader from Applications. The first time, macOS says it cannot check the app for malware, because the app is not signed with an Apple developer account. This is expected. Close that message.",
  "Right-click (or Control-click) Claude Trader in Applications, choose Open, then press Open in the box that appears. Or: System Settings, Privacy and Security, scroll down, press Open Anyway next to Claude Trader, and confirm.",
  "You only do this once. After that it opens normally, and updates install by themselves (the updates are signed with the app's own key).",
];

export const MAC_INSTALL_NOTE = "The Chrome extension is installed the same way as on Windows (see Startup and browser). The app and the extension need Google Chrome for Mac. Your data folder is in your Library folder by default (Settings, Storage shows the exact place and lets you move it to an external drive).";
