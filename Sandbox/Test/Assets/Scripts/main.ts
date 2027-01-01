import { ZenithScript, zenithRegister, log, time, steam } from "zenith-sdk";

class Mover extends ZenithScript {
	x = 0;

  readyToGo() {
  		log.info(`Hello, ${steam.playerName() ?? "player without Steam"}!`);
    steam.mark("steam_flag", "Start", "The mover started", false);

		log.info("Mover from TypeScript is ready to go");
	}

	frame() {
		this.x += 5 * time.delta();
		log.info(`x = ${this.x}`);
	}
}

export const zenithScript = zenithRegister({ Mover });
