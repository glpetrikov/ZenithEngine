// world zenith:main/script@0.1.0
export type * as ZenithLoggingLog010 from './interfaces/zenith-logging-log.js'; // import zenith:logging/log@0.1.0
export type * as ZenithSteamSteam010 from './interfaces/zenith-steam-steam.js'; // import zenith:steam/steam@0.1.0
export type * as ZenithTimeTime010 from './interfaces/zenith-time-time.js'; // import zenith:time/time@0.1.0
export * as zenithScript from './interfaces/zenith-main-zenith-script.js'; // export zenith:main/zenith-script@0.1.0
/** Permanently stop this instance and dispose guest-owned host resources. */
export const _util: { stop(): void; whenIdle(): Promise<void>; };
