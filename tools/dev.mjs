#!/usr/bin/env node
// Runs your own test bot on this PC, so a change can be tried in seconds instead of going through CI and the server.
//
//   node tools/dev.mjs            set up what's missing, check .env, and start the bot (Ctrl+C stops it)
//   node tools/dev.mjs --check    the same without starting it
//
// Each person has their own bot application and token (docs/DESIGN.md, "Test bots"). Music needs CMake (to build) and
// yt-dlp (to run): both go into .dev/ in this folder, never system-wide, with yt-dlp at the version the live bot uses.
import { execFileSync, spawn } from 'node:child_process';
import { existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { delimiter, join } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

/** The settings in a .env file, as dotenvy reads the simple ones: NAME=value, # comments, optional quotes. */
export function readEnv(text) {
  const settings = {};
  for (const line of text.split(/\r?\n/)) {
    const m = line.match(/^\s*(?:export\s+)?([A-Z_][A-Z0-9_]*)\s*=\s*(.*?)\s*$/i);
    if (!m) continue;
    const quoted = m[2].match(/^(["'])(.*)\1$/);
    settings[m[1]] = quoted ? quoted[2] : m[2].replace(/(^|\s+)#.*$/, '');
  }
  return settings;
}

/** What's wrong with the settings for a test bot, in plain sentences that never show a value. */
export function problems(settings) {
  const found = [];
  if (!settings.DISCORD_TOKEN) {
    found.push("DISCORD_TOKEN is empty: put YOUR test bot's token there (developer portal > your application > Bot > Reset Token). Never the live bot's: both would answer everything.");
  }
  // Without it the commands would register everywhere, slowly, which is only right for the live bot.
  if (!/^\d{17,20}$/.test(settings.DEV_GUILD_ID ?? '')) {
    found.push("DEV_GUILD_ID isn't a server ID: in Discord, turn on Settings > Advanced > Developer Mode, then right-click the test server > Copy Server ID.");
  }
  return found;
}

/** The pip packages: yt-dlp exactly as the Dockerfile has it, and CMake. */
export function packages(dockerfile) {
  const pinned = dockerfile.match(/yt-dlp(?:-ejs)?==[\w.]+/g) ?? [];
  if (pinned.length !== 2) throw new Error('The Dockerfile should name yt-dlp and yt-dlp-ejs once each.');
  return [...pinned, 'cmake'];
}

// --- Doing it (not unit-tested: the rules above are) ---

const root = fileURLToPath(new URL('..', import.meta.url));
const dev = join(root, '.dev');
const bin = join(dev, 'venv', process.platform === 'win32' ? 'Scripts' : 'bin');

function works(command, ...args) {
  try {
    execFileSync(command, args, { stdio: 'ignore' });
    return true;
  } catch {
    return false;
  }
}

function setUp() {
  const wanted = packages(readFileSync(join(root, 'Dockerfile'), 'utf8')).join(' ');
  const stamp = join(dev, 'installed.txt');
  if (existsSync(stamp) && readFileSync(stamp, 'utf8') === wanted) return;
  // yt-dlp needs Python 3.10 or newer.
  const recent = 'import sys; sys.exit(sys.version_info < (3, 10))';
  const python = ['python', 'python3', 'py'].find((name) => works(name, '-c', recent));
  if (!python) throw new Error('Python 3.10 or newer is needed: get it from https://www.python.org/downloads/, then open a new terminal.');
  console.log(`Setting up ${wanted} in .dev/ (once, about a minute)...`);
  mkdirSync(dev, { recursive: true });
  execFileSync(python, ['-m', 'venv', join(dev, 'venv')], { stdio: 'inherit' });
  execFileSync(join(bin, 'python'), ['-m', 'pip', 'install', '--quiet', '--disable-pip-version-check', ...wanted.split(' ')], { stdio: 'inherit' });
  writeFileSync(stamp, wanted);
}

function main(argv) {
  if (!works('cargo', '--version')) throw new Error('Rust is needed: get it from https://rustup.rs, then open a new terminal.');
  if (Number(process.versions.node.split('.')[0]) < 22) throw new Error('Node 22 or newer is needed (yt-dlp uses it too).');
  setUp();
  const file = join(root, '.env');
  if (!existsSync(file)) throw new Error('There is no .env yet: copy .env.example to .env and fill in DISCORD_TOKEN and DEV_GUILD_ID.');
  const wrong = problems(readEnv(readFileSync(file, 'utf8')));
  if (wrong.length > 0) throw new Error(`.env needs a fix:\n- ${wrong.join('\n- ')}`);
  if (argv.includes('--check')) {
    console.log('Ready: `node tools/dev.mjs` starts your test bot.');
    return;
  }
  const env = {
    ...process.env,
    PATH: `${bin}${delimiter}${process.env.PATH ?? process.env.Path}`,
    YTDLP: 'yt-dlp --js-runtimes node',
    HEALTH_PORT: '18080', // 8080 is often taken
    TUNING_DIR: join(root, 'src', 'music'), // saving eq.txt or duck.txt there changes the sound at once
  };
  if (process.platform === 'win32') delete env.Path; // the same variable to Windows: only one may be passed on
  const bot = spawn('cargo', ['run'], { cwd: root, env, stdio: 'inherit' });
  process.on('SIGINT', () => {}); // Ctrl+C reaches the bot too: let it stop first
  bot.on('exit', (code) => process.exit(code ?? 0));
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? '').href) {
  try {
    main(process.argv.slice(2));
  } catch (e) {
    console.error(e.message);
    process.exit(1);
  }
}
