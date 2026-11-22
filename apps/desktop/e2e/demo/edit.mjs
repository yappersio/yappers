// Edit verified, real footage. Cuts remove idle/repeated work; playback stays 1x.
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { copyFile, mkdir, readFile, writeFile } from 'node:fs/promises';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { ffmpegDefault } from './config.mjs';

const source = process.argv[2];
const short = process.argv.includes('--short');
const story = process.argv.includes('--story');
const editName = story ? 'product-demo-90s' : short ? '60s-final' : 'full';
assert.ok(source && path.isAbsolute(source));
const take = JSON.parse(await readFile(path.join(source, 'take.json'), 'utf8'));
assert.equal(take.completed, true, 'Edit only a fully verified take');
const repo = fileURLToPath(new URL('../../../../', import.meta.url));
const destination = path.join(repo, 'target', 'demo-recordings', path.basename(path.dirname(source)));
await mkdir(destination, { recursive: true });
const work = path.join(destination, story ? 'edit-product-demo-90s' : short ? 'edit-60s-final' : 'edit');
await mkdir(work); // Never overwrite a previous edit.
await copyFile('C:/Windows/Fonts/segoeui.ttf', path.join(work, 'ui.ttf'));
await copyFile(path.join(source, 'take.json'), path.join(destination, 'take.json'));
await copyFile(path.join(source, 'hub-demo.mp4'), path.join(destination, 'hub-demo-raw.mp4'));

const groups = [];
function group(title, specs) { groups.push({ title, shots: specs }); }
// A negative start selects the final N seconds, including the visible result.
const s = (name, start, seconds, caption) => ({ name, start, seconds, caption });
group('Three people. Three perspectives.', [
  s('intro-alice', 2, 2.8), s('intro-bob', 2, 2.8), s('intro-kevin', 2, 2.8),
]);
group('Connect with your people', [
  s('friend-request-0-1', 7.5, 5.5), s('friend-accept-1-0', 5.2, 6.4),
  s('friend-accept-2-0', -4, 4, 'Kevin joins the circle'),
]);
group('Create a space. Bring everyone in.', [
  s('create-workshop', 5, 4.8, 'Alice creates The Workshop'),
  s('invite-0-1-general', 11, 5.3, 'An invitation for Bob'),
  s('join-1-general', 5.5, 6.4, 'Bob joins The Workshop'),
  s('join-2-general', -4, 4, 'Kevin joins The Workshop'),
]);
group('Same conversation. Your own style.', [
  s('chat-general-0', -5, 5), s('chat-general-1', -5, 5), s('chat-general-2', -5, 5),
]);
group('Different spaces for different conversations', [
  s('create-after-hours', 5, 4.8, 'Bob creates After Hours'),
  s('join-0-weekend', -4, 4, 'Alice joins After Hours'),
  s('chat-weekend-0', -4.5, 4.5), s('chat-weekend-1', -4, 4),
  s('return-workshop-alice', 1.5, 4.4, 'Back to The Workshop'),
  s('return-workshop-bob', 1.5, 4.4, 'The conversations stay separate'),
]);
group('Share it. Keep it offline.', [
  s('share-file', -5.6, 5.6, 'Alice shares the logo'),
  s('download-file', 1, 5.5, 'Bob downloads it'),
]);
group('Alice goes offline. The conversation continues.', [
  s('chat-general-going-offline', -4.5, 4.5, 'Alice closes her app'),
  ...Array.from({length: 10}, (_, i) => s(`chat-general-offline-${i + 1}`, -3.4, 3.4,
    `Alice offline / message ${String(i + 1).padStart(2, '0')} of 10`)),
  s('offline-share-file', 1.3, 5, 'Bob shares a checklist while Alice is offline'),
]);
group('Come back. Catch up.', [
  s('alice-catches-up', 1, 7.8, 'Same Alice. All ten messages are here.'),
  s('alice-downloads-missed-file', 1.2, 5.4, 'The missed file is here, too.'),
  s('chat-general-caught-up', -4.7, 4.7, 'Back in the conversation'),
]);
group('One lounge. Everyone together.', [
  s('voice-join-alice', 1.2, 4.8, 'Alice joins / microphone transmission off'),
  s('voice-join-bob', 1.2, 4.8, 'Bob joins / microphone transmission off'),
  s('voice-join-kevin', 1.2, 4.8, 'Kevin joins / microphone transmission off'),
]);
group('HUB / Built on iroh', [
  s('voice-group-alice', 1, 2.6), s('voice-group-bob', 1, 2.6),
  s('voice-group-kevin', 1, 3.8, 'Three people. Connected.'),
]);

if (short) {
  groups.length = 0;
  group('HUB / Three people. Three perspectives.', [
    s('intro-alice', 2, 1.44), s('intro-bob', 2, 1.44), s('intro-kevin', 2, 1.60),
  ]);
  group('Connect with your people', [
    s('friend-request-0-1', 8.5, 2.60, 'Alice sends a friend request'),
    s('friend-accept-1-0', -2.64, 2.64, 'Bob accepts'),
  ]);
  group('A space for your people', [
    s('create-workshop', 7.7, 2.20, 'Create The Workshop'),
    s('invite-0-1-general', 12.2, 2.24, 'Invite a friend'),
    s('join-1-general', 7.5, 3.04, 'Bob joins'),
  ]);
  group('Same conversation. Your own style.', [
    s('chat-general-0', -2.2, 2.20), s('chat-general-1', -2.12, 2.12),
    s('chat-general-2', -2.16, 2.16),
  ]);
  group('Different spaces. Different conversations.', [
    s('chat-weekend-0', -2.24, 2.24, 'After Hours / weekend plans'),
    s('return-workshop-alice', 1.8, 3.00, 'Switch back to The Workshop'),
  ]);
  group('Share it. Keep it offline.', [
    s('share-file', -3.04, 3.04, 'Alice shares the logo'),
    s('download-file', 2.8, 3.20, 'Bob downloads it'),
  ]);
  group('Alice offline. The conversation continues.', [
    s('chat-general-going-offline', -2.60, 2.60, 'Alice closes her app'),
    s('chat-general-offline-1', -2.28, 2.28, 'Bob keeps the conversation going'),
    s('chat-general-offline-10', -2.60, 2.60, 'Ten messages later...'),
    s('offline-share-file', 2, 4.24, 'A new file / Alice is still offline'),
  ]);
  group('Come back. Catch up.', [
    s('alice-catches-up', 4.5, 4.40, 'Alice returns / all ten messages sync'),
    s('alice-downloads-missed-file', 2.8, 3.84, 'The missed file downloads, too.'),
  ]);
  group('HUB / Built on iroh', [
    s('voice-join-alice', 2, 2.20, 'Join the lounge / microphone transmission off'),
    s('voice-join-bob', 2, 2.20, 'Join the lounge / microphone transmission off'),
    s('voice-join-kevin', 2, 2.20, 'Join the lounge / microphone transmission off'),
    s('voice-group-kevin', 2, 2.12, 'HUB / Three people. Connected. / Built on iroh'),
  ]);
}

if (story) {
  // Keep complete typing -> send -> readable result, then cut to the receiver.
  // A small number of continuous actions replaces the feature montage.
  groups.length = 0;
  group('Connect', [
    s('friend-request-0-1', 6.5, 6.6, 'Start with a friend request.'),
    s('friend-accept-1-0', 5.1, 6.6, 'Bob accepts. The connection is made.'),
    s('invite-0-1-general', 7.8, 7.6, 'Invite Bob into The Workshop.'),
    s('join-1-general', 5, 7.6, 'One invitation. A shared space.'),
  ]);
  group('Talk and share', [
    s('chat-general-0', 1.6, 9, 'Your space. Your people.'),
    s('chat-general-1', 1.6, 9, 'A conversation, across themes.'),
    s('return-workshop-alice', 1, 4, 'Switch spaces. Keep conversations separate.'),
    s('share-file', 1.4, 10, 'Share something with the group.'),
    s('download-file', 1.5, 5, 'Received. Downloaded. Kept offline.'),
  ]);
  group('Pick up where you left off', [
    s('chat-general-offline-10', 1.5, 9, 'Later / Alice is offline. The group keeps talking.'),
    s('alice-catches-up', 0.8, 8, 'Alice returns / ten messages are waiting.'),
    s('alice-downloads-missed-file', 2.6, 4, 'The file shared while Alice was away.'),
    s('voice-join-kevin', 1.2, 6, 'Join the lounge / HUB, built on iroh.'),
  ]);
}

async function run(args) {
  const child = spawn(ffmpegDefault, ['-hide_banner', '-loglevel', 'error', '-n', ...args],
    { cwd: work, windowsHide: true, stdio: ['ignore', 'ignore', 'inherit'] });
  await new Promise((resolve, reject) => {
    child.once('error', reject);
    child.once('close', code => code === 0 ? resolve() : reject(new Error(`FFmpeg exited ${code}`)));
  });
}
const edit = { source, originalSeconds: take.chapters.reduce((a, c) => a + c.seconds, 0),
  style: story ? 'continuous actions, real-time typing, receiver cuts' : 'feature montage',
  playbackSpeed: 1, audio: 'none', transitionSeconds: 0.24, chapters: [] };
let elapsed = 0;
for (let g = 0; g < groups.length; g++) {
  const { title, shots } = groups[g];
  const inputs = [];
  const filters = [];
  const selected = [];
  for (let i = 0; i < shots.length; i++) {
    const shot = shots[i];
    const index = take.chapters.findIndex(c => c.name === shot.name);
    assert.ok(index >= 0, `Missing footage ${shot.name}`);
    const chapter = take.chapters[index];
    const start = shot.start < 0 ? chapter.seconds + shot.start : shot.start;
    assert.ok(start >= 0 && start + shot.seconds <= chapter.seconds + 0.001, `Trim outside ${shot.name}`);
    const filename = `${String(index + 1).padStart(2, '0')}-${shot.name}.mp4`;
    inputs.push('-ss', String(start), '-t', String(shot.seconds), '-i', path.join(source, filename));
    const caption = story ? shot.caption ?? title : `${String(g + 1).padStart(2, '0')} / ${shot.caption ?? title}`;
    const person = `${chapter.person} / ${chapter.theme}`;
    await writeFile(path.join(work, `title-${g}-${i}.txt`), caption);
    await writeFile(path.join(work, `person-${g}-${i}.txt`), person);
    const accent = {Alice: 'c9ec24', Bob: 'ed914e', Kevin: '54c6f0'}[chapter.person];
    filters.push(`[${i}:v]fps=25,settb=AVTB,setpts=PTS-STARTPTS,scale=-2:1016:flags=lanczos,` +
      `pad=1920:1080:(ow-iw)/2:64:color=0x0b0e12,setsar=1,format=yuv420p,` +
      `drawbox=x=0:y=0:w=7:h=64:color=0x${accent}:t=fill,` +
      `drawtext=fontfile=ui.ttf:textfile=title-${g}-${i}.txt:fontsize=25:fontcolor=white:x=30:y=19,` +
      `drawtext=fontfile=ui.ttf:textfile=person-${g}-${i}.txt:fontsize=23:fontcolor=0x${accent}:x=w-tw-30:y=20[v${i}]`);
    selected.push({name: shot.name, person: chapter.person, sourceStart: start, seconds: shot.seconds, caption});
  }
  let label = 'v0';
  let duration = shots[0].seconds;
  for (let i = 1; i < shots.length; i++) {
    filters.push(`[${label}][v${i}]xfade=transition=fade:duration=0.24:offset=${(duration - 0.24).toFixed(3)}[x${i}]`);
    duration += shots[i].seconds - 0.24;
    label = `x${i}`;
  }
  const file = `chapter-${String(g + 1).padStart(2, '0')}.mp4`;
  console.log(`Editing ${g + 1}/${groups.length}: ${title} (${duration.toFixed(1)} s)`);
  await run([...inputs, '-filter_complex_threads', '2', '-filter_complex', filters.join(';'),
    '-map', `[${label}]`, '-an', '-c:v', 'libx264', '-threads', '4', '-preset', 'fast', '-crf', '19',
    '-pix_fmt', 'yuv420p', '-r', '25', '-movflags', '+faststart', file]);
  edit.chapters.push({ title, start: elapsed, seconds: duration, file, shots: selected });
  elapsed += duration;
  await writeFile(path.join(destination, `edit-${editName}.json`), JSON.stringify(edit, null, 2));
}
await writeFile(path.join(work, 'chapters.txt'), edit.chapters.map(c => `file '${c.file}'`).join('\n'));
const output = path.join(destination, story ? 'hub-product-demo-90s.mp4' : short ? 'hub-demo-60s-final.mp4' : 'hub-demo.mp4');
await run(['-f', 'concat', '-safe', '1', '-i', 'chapters.txt', '-c', 'copy', '-an', '-movflags', '+faststart', output]);
edit.output = output;
edit.seconds = elapsed;
await writeFile(path.join(destination, `edit-${editName}.json`), JSON.stringify(edit, null, 2));
await writeFile(path.join(destination, `README-${editName}.txt`),
  (story ? 'hub-product-demo-90s.mp4: 90 seconds; thirteen continuous action scenes; typing and sending kept at original speed.\n' : '') +
  (short ? 'hub-demo-60s-final.mp4: 60-second final cut.\n' : '') +
  'hub-demo.mp4: edited English demo, silent, real-time selected footage with brief screen transitions.\n' +
  'hub-demo-raw.mp4: complete chronological source recording.\n' +
  'Three real clients on one Windows machine; separate data directories.\n' +
  'Alice actually stops and restarts with the same data directory. All 10 messages and the missed attachment were verified.\n' +
  'Voice-room participation is shown; no microphone audio is transmitted.\n' +
  'edit.json documents every cut. take.json documents the original take.\n');
console.log(JSON.stringify({ output, seconds: elapsed }, null, 2));
