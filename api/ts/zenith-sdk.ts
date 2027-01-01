import * as log from "zenith:logging/log@0.1.0";
import * as steam from "zenith:steam/steam@0.1.0";

export { log, steam };

let delta = 0;
let fixedDelta = 0;

export const time = {
	delta: () => delta,
	fixedDelta: () => fixedDelta,
};

export abstract class ZenithScript {
	readyToGo(): void {}
	frame(): void {}
	fixedFrame(): void {}
	lateFrame(): void {}
	onEnable(): void {}
	onDisable(): void {}
	onDestroy(): void {}
}

type ScriptClass = new () => ZenithScript;

class ZenithScriptResource implements Disposable {
	private disposed = false;

	constructor(private inner: ZenithScript) {}

	readyToGo(): void {
		this.inner.readyToGo();
	}
	frame(): void {
		this.inner.frame();
	}
	fixedFrame(): void {
		this.inner.fixedFrame();
	}
	lateFrame(): void {
		this.inner.lateFrame();
	}
	onEnable(): void {
		this.inner.onEnable();
	}
	onDisable(): void {
		this.inner.onDisable();
	}
	onDestroy(): void {
		if (!this.disposed) {
			this.disposed = true;
			this.inner.onDestroy();
		}
	}

	[Symbol.dispose](): void {
		this.onDestroy();
	}
}

let scripts: Record<string, ScriptClass> = {};

export const zenithScript = {
	ZenithScript: ZenithScriptResource,

	listScripts(): string[] {
		return Object.keys(scripts);
	},

	create(name: string): ZenithScriptResource | undefined {
		const ScriptType = scripts[name];
		return ScriptType ? new ZenithScriptResource(new ScriptType()) : undefined;
	},

	updateTime(newDelta: number, newFixedDelta: number): void {
		delta = newDelta;
		fixedDelta = newFixedDelta;
	},
};

export function zenithRegister(registry: Record<string, ScriptClass>) {
	scripts = registry;
	return zenithScript;
}
