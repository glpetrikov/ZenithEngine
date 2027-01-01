/** @module Interface zenith:steam/steam@0.1.0 **/
export function isAvailable(): boolean;
export function playerName(): string | undefined;
/**
 * Like "english" or "russian"
 */
export function language(): string | undefined;
export function isSteamDeck(): boolean;
/**
 * "friends", "achievements", "settings" and so on
 */
export function openOverlay(page: string): void;
export function isOverlayOpen(): boolean;
/**
 * Rich Presence, `none` removes the key
 */
export function setStatus(key: string, value: string | undefined): boolean;
export function unlock(achievement: string): void;
/**
 * Takes the achievement back, meant for testing
 */
export function lock(achievement: string): void;
export function counter(name: string): number | undefined;
export function add(counter: string, amount: number): void;
/**
 * Steam keeps only the best score of the player
 */
export function submitScore(leaderboard: string, score: number): void;
/**
 * Asks for the top 10, it comes to `top-scores` a bit later
 */
export function refreshScores(leaderboard: string): void;
export function topScores(leaderboard: string): Array<Score>;
/**
 * A mark on the game recording. Steam suggests a clip for `epic` ones
 */
export function mark(icon: string, title: string, description: string, epic: boolean): void;
/**
 * The color of the recording: the game or a menu
 */
export function setPlaying(playing: boolean): void;
export interface Score {
  place: number,
  player: string,
  score: number,
}
