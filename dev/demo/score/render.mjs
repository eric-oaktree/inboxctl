// Offline Strudel/SuperDough rendering and video composition. No live app.
import fs from 'node:fs/promises';
import path from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { spawnSync } from 'node:child_process';
import { build } from 'esbuild';

import * as webAudio from 'node-web-audio-api';

const here = path.dirname(fileURLToPath(import.meta.url));
const [manifestPath, scorePath] = process.argv.slice(2);
const manifest = JSON.parse(await fs.readFile(manifestPath, 'utf8'));
const out = path.dirname(manifestPath);
const cache = path.join(here, '.cache');
await fs.mkdir(cache, { recursive: true });

// Strudel's browser dependencies publish their ESM entry as "module".
// Bundle using that field instead of Node's CommonJS entry selection.
const enginePath = path.join(cache, 'engine.mjs');
await build({
  stdin: { contents: 'export * from "@strudel/core"; export * from "@strudel/mini"; export * from "superdough"; export { setLogger as setDoughLogger } from "superdough";', resolveDir: here },
  bundle: true, format: 'esm', platform: 'browser', mainFields: ['module', 'main'], outfile: enginePath,
});
Object.assign(globalThis, webAudio);
const engine = await import(pathToFileURL(enginePath));
const logged = new Set();
engine.setDoughLogger(message => {
  if (message.includes('] error:')) throw new Error(message);
  if (!logged.has(message)) console.log(message);
  logged.add(message);
});
const sampleRate = 48000;
const context = new webAudio.OfflineAudioContext(2, Math.ceil(manifest.duration * sampleRate), sampleRate);
engine.setAudioContext(context);
engine.registerSynthSounds();
// Offline scheduling queues the entire score before rendering begins.
engine.setMaxPolyphony(100000);
let cps;
const scope = Object.fromEntries(["note", "mini", "s", "stack", "arrange", "timeCat", "silence"].map(key => [key, engine[key]]));
scope.setcps = value => { cps = value; };
scope.setcpm = value => { cps = value / 60; };
const source = await fs.readFile(scorePath, 'utf8');
const pattern = new Function(...Object.keys(scope), source.replace(/\$\s*:\s*stack\(/, 'return stack(').replace(/\nstack\(/, '\nreturn stack('))(...Object.values(scope));
if (!pattern?.queryArc || !Number.isFinite(cps) || cps <= 0) throw new Error('Invalid Strudel score');
const events = pattern.queryArc(0, manifest.duration * cps)
  .filter(h => h.hasOnset() && (h.value.gain ?? 1) > 0)
  .sort((a, b) => Number(a.whole.begin) - Number(b.whole.begin));
console.log(`Rendering ${events.length} Strudel events through SuperDough`);
await fs.writeFile(path.join(out, 'audio-events.json'), JSON.stringify(events.map(hap => ({
  ms: Number(hap.whole.begin) / cps * 1000, note: hap.value.note, sound: hap.value.s,
  gain: hap.value.gain
})), null, 2));
for (const hap of events) {
  await engine.superdough({ ...hap.value }, Number(hap.whole.begin) / cps,
    (Math.min(Number(hap.whole.end), Number(hap.part.end)) - Number(hap.whole.begin)) / cps, cps, Number(hap.whole.begin));
}
const audio = await context.startRendering();
const left = audio.getChannelData(0), right = audio.getChannelData(1);
const wav = Buffer.alloc(44 + left.length * 4);
wav.write('RIFF'); wav.writeUInt32LE(wav.length - 8, 4); wav.write('WAVEfmt ', 8);
wav.writeUInt32LE(16, 16); wav.writeUInt16LE(1, 20); wav.writeUInt16LE(2, 22);
wav.writeUInt32LE(sampleRate, 24); wav.writeUInt32LE(sampleRate * 4, 28);
wav.writeUInt16LE(4, 32); wav.writeUInt16LE(16, 34); wav.write('data', 36);
wav.writeUInt32LE(left.length * 4, 40);
let peak = 0, energy = 0;
for (let i = 0; i < left.length; i++) {
  if (!Number.isFinite(left[i]) || !Number.isFinite(right[i])) throw new Error('Non-finite audio sample');
  peak = Math.max(peak, Math.abs(left[i]), Math.abs(right[i]));
  energy += left[i] ** 2 + right[i] ** 2;
}
if (peak < 0.0001) throw new Error('Rendered audio is silent');
// Preserve dynamics; leave headroom and fade the final sustained notes.
const gain = 0.82 / peak;
for (let i = 0; i < left.length; i++) {
  const seconds = i / sampleRate;
  const fade = Math.min(1, seconds / 0.08, Math.max(0, (manifest.duration - seconds) / 1.2));
  wav.writeInt16LE(Math.round(left[i] * gain * fade * 32767), 44 + i * 4);
  wav.writeInt16LE(Math.round(right[i] * gain * fade * 32767), 46 + i * 4);
}
await fs.writeFile(path.join(out, 'github-rules.wav'), wav);
await fs.writeFile(path.join(out, 'audio-check.json'), JSON.stringify({ events: events.length, duration: manifest.duration,
  sample_rate: sampleRate, channels: 2, raw_peak: peak, raw_rms: Math.sqrt(energy / (left.length * 2)), output_peak_limit: 0.82 }, null, 2));

const ffmpeg = ["-hide_banner", "-loglevel", "warning", "-y", "-i", manifest.video,
  "-i", path.join(out, "github-rules.wav"), "-map", "0:v:0", "-map", "1:a:0",
  "-c:v", "copy", "-c:a", "aac", "-b:a", "192k", "-t", String(manifest.duration),
  "-movflags", "+faststart", path.join(out, "github-rules-with-music.mp4")];
console.log("Adding music to the original video stream");
const result = spawnSync("ffmpeg", ffmpeg, { stdio: "inherit" });
if (result.error) throw result.error;
if (result.status !== 0) throw new Error(`ffmpeg exited ${result.status}`);
console.log("Video and soundtrack written to " + out);
