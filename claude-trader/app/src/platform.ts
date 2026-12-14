// Which computer the app window runs on. Used only to pick plain example text (drive names, where a folder opens).
export function isMacOS(nav: { platform?: string; userAgent?: string } | undefined = typeof navigator === "undefined" ? undefined : navigator): boolean {
  return /mac/i.test(nav?.platform || nav?.userAgent || "");
}

/** A sample folder on another drive. */
export function exampleFolder(mac: boolean = isMacOS()): string {
  return mac ? "/Volumes/MyDrive/ClaudeTraderData" : "D:\\ClaudeTraderData";
}
