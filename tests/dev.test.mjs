import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { packages, problems, readEnv } from '../tools/dev.mjs';

const GUILD = '123456789012345678';

test('reads a .env file', () => {
  const text = `# a comment\r\nDISCORD_TOKEN=a.b.c\r\nDEV_GUILD_ID = "${GUILD}"\nGEMINI_API_KEY=\nYTDLP=yt-dlp # the default\n`;
  assert.deepEqual(readEnv(text), { DISCORD_TOKEN: 'a.b.c', DEV_GUILD_ID: GUILD, GEMINI_API_KEY: '', YTDLP: 'yt-dlp' });
});

test('a filled-in .env is fine', () => {
  assert.deepEqual(problems({ DISCORD_TOKEN: 'a.b.c', DEV_GUILD_ID: GUILD }), []);
});

test('the example file as it ships is not', () => {
  const example = readFileSync(new URL('../.env.example', import.meta.url), 'utf8');
  assert.equal(problems(readEnv(example)).length, 2);
});

test('a test bot needs its server, so it never registers commands everywhere', () => {
  assert.match(problems({ DISCORD_TOKEN: 'a.b.c' })[0], /DEV_GUILD_ID/);
  assert.match(problems({ DISCORD_TOKEN: 'a.b.c', DEV_GUILD_ID: 'my server' })[0], /DEV_GUILD_ID/);
});

test('what is wrong never shows a secret', () => {
  const text = problems({ DISCORD_TOKEN: 'sec.ret.token', DEV_GUILD_ID: 'x' }).join();
  assert.ok(!text.includes('sec.ret'));
});

test('yt-dlp comes at the version in the Dockerfile', () => {
  const real = packages(readFileSync(new URL('../Dockerfile', import.meta.url), 'utf8'));
  assert.match(real[0], /^yt-dlp==\d/);
  assert.match(real[1], /^yt-dlp-ejs==\d/);
  assert.throws(() => packages('FROM scratch'));
});
