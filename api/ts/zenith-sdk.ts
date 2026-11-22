import * as log from "zenith:logging/log@0.1.0";

export { log };

let delta = 0;
let fixedDelta = 0;

export const time = {
	delta: () => delta,
	fixedDelta: () => fixedDelta,
};

export abstract class Script {
	readyToGo(): void {}
	frame(): void {}
	fixedFrame(): void {}
	lateFrame(): void {}
	onEnable(): void {}
	onDisable(): void {}
	onDestroy(): void {}
}

type ScriptClass = new () => Script;

class ZenithScript {
	constructor(private inner: Script) {}

	readyToGo() { this.inner.readyToGo(); }
	frame() { this.inner.frame(); }
	fixedFrame() { this.inner.fixedFrame(); }
	lateFrame() { this.inner.lateFrame(); }
	onEnable() { this.inner.onEnable(); }
	onDisable() { this.inner.onDisable(); }
	onDestroy() { this.inner.onDestroy(); }
}

export function zenithRegister(scripts: Record<string, ScriptClass>) {
	return {
		ZenithScript,
		listScripts: () => Object.keys(scripts),
		create(name: string) {
			const ScriptType = scripts[name];
			return ScriptType ? new ZenithScript(new ScriptType()) : undefined;
		},
		updateTime(newDelta: number, newFixedDelta: number) {
			delta = newDelta;
			fixedDelta = newFixedDelta;
		},
	};
}
