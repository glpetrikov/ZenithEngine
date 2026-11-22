/** @module Interface zenith:main/zenith-script@0.1.0 **/
export function listScripts(): Array<string>;
export function create(name: string): ZenithScript | undefined;
export function updateTime(delta: number, fixedDelta: number): void;

export class ZenithScript implements Disposable {
  /**
   * This type does not have a public constructor.
   */
  private constructor();
  readyToGo(): void;
  frame(): void;
  fixedFrame(): void;
  lateFrame(): void;
  onEnable(): void;
  onDisable(): void;
  onDestroy(): void;
  [Symbol.dispose](): void;
}
