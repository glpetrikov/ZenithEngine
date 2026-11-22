import { Script, zenithRegister, log, time } from "zenith-sdk";

class Mover extends Script {
	x = 0;

	readyToGo() {
		log.info("Mover from TypeScript is ready to go");
	}

	frame() {
		this.x += 5 * time.delta();
		log.info(`x = ${this.x}`);
	}
}

export const zenithScript = zenithRegister({ Mover });
