# Design

What the bot does and how it's built. Update this in the same PR when a decision changes (CLAUDE.md).

## What it does

- `/roll [n]`: a random number from 1 to 100 (or to `n`, up to a billion), posted for everyone, pinging no one:
  "@user you rolled 57!". A double (two or more of the same digit: 11, 22, 333) gets "@user BOOM!! You rolled 77"
  instead (#45). The people listed in `src/skew.md` (one Discord user ID per `- ` line) roll doubles 3 times as
  often; each double, and each other number, stays equally likely. The list is public on purpose: friends finding it
  is part of the joke. It's read at build time, so a change needs a deploy. It replaced #5's best-of-N `LUCK` table,
  which was still empty. The dice are passed in, so tests use fixed rolls.
- `/nickname [name]` (Manage Server by default): the bot's name in this server, or its own name again when left
  empty. Discord stores it, so there's nothing in the database. Needs the Change Nickname permission.
- `/ping`: answers with the gateway latency, to prove that the setup works.
- `/roles-setup`, `/addrole`, `/removerole` and reaction roles: see Roles below.
- X links: a link to a post on x.com or twitter.com gets a fixed link, plus a Translate button when it isn't in
  English: see X links below.
- **@-mention the bot** with a message, or reply to one of its messages: it answers with Google Gemini, in the
  character written in `src/personality.txt` (see AI below). This replaced `/chat`.
- **She remembers** people and the server: see Memory below.
- **"whitelist me, I'm Steve_99"**: asks for a place on the Minecraft server (see Minecraft whitelist below).
- `/summarize since:<30m, 2h, 1d…>`: a Gemini summary of the channel's recent messages, only for you (see
  Summaries below).
- **Reply to a message with `@bot purge`** to move it and what follows into a thread (see Purge below).
- **Call and response** (`src/meow.rs`): `:3` gets `:3` (#27); `hu` or `boo` gets `tao!` and `who?` gets
  `xiangling` (#37). Only when that is the whole message (any case), never from a bot, each answer at most once every
  10 s per channel, and not in a roles channel. More pairs go in `REPLIES`.

- `/play`, `/skip`, `/pause`, `/resume`, `/stop`, `/queue`: music in a voice channel (see Music below).
- `/time [place]`: what time it is in a city, country or time zone (your own when left out), in her voice. Asking
  "@bot what time is it in Morocco?" works too. `/timezone [place]` saves your zone (Vancouver until you do), and a
  time she announces ("league at 6pm") shows in each reader's own zone (see The time somewhere below).

## Stack

- **Rust**, stable, edition 2024 (`rust-version` 1.88 in `Cargo.toml`).
- **[poise](https://docs.rs/poise) 0.7** on **serenity 0.12**: the command framework. A command is an async
  function with `#[poise::command(slash_command)]`; its doc comment becomes its description in Discord.
- **tokio**: the async runtime. **dotenvy**: reads a local `.env` in development.

Chosen by Matt and Nathan (Dec 16). Why Rust over discord.js: the compiler catches most
mistakes before the bot runs, and it ships as one small binary that's cheap to host. What it costs: slow first
builds, and tests have to avoid serenity's HTTP client, which is hard to fake (see Testing).

## How it's built

- **Slash commands and @-mentions**, no prefix commands. Two privileged intents: **Presence** (for `/listen`) and **Message Content** (switched on in
  the developer portal), so the AI can read the channel's recent messages as context. #9 and #11 need it too.
- **Settings** come from the environment (`src/config.rs`): `DISCORD_TOKEN` (required) and `DEV_GUILD_ID`
  (optional). With `DEV_GUILD_ID` set, commands register in that server and appear at once. Without it, they
  register globally, which can take a while to show up. The token never appears in logs or errors.
- **Registration** happens on every start, from `commands::all()`.
- **Shared state** lives in `Data` (`src/main.rs`).
- **Storage** (#7): one SQLite file, `DATABASE_PATH` (default `bot.db` locally, `/data/bot.db` in the image), through
  `rusqlite` with SQLite built in (no system library). `Data.db` (`src/db/`) runs every query on tokio's blocking
  pool (`db.call(|conn| ...)`). The schema is a list of migrations in `src/db/mod.rs`, applied at startup in order and
  counted in `PRAGMA user_version`: add a new entry for a new table, never edit one that has shipped. A database
  from a newer bot is refused rather than guessed at. WAL mode, so a crash can't corrupt it. Tests use
  `Db::in_memory()`.

## Roles (#8)

A `#roles` channel where people react to get roles. Nathan's rules (Dec 16):

- **`/roles-setup`** (Administrator by default) makes `#roles` in the category it's run from, unless a `roles` channel already
  exists. Members can read it and click the existing reactions, but can't post or add new reactions there. Anything
  posted there anyway (admins can) is deleted (the bot keeps the list of roles channels in memory, so other
  messages cost no database query), and stray reactions on the list are removed. If the channel is
  deleted, the roles are kept, and the next `/roles-setup` lists them again.
- **`/addrole name emoji [colour]`** is for **anyone**. So it only ever **creates** a new role, with **no permissions**,
  mentionable: it's for @-ing a group. It never attaches an existing role, refuses a name the server already has (any
  case), allows 3 per person per hour, and one role per emoji per server. Colour: 12 named colours (autocomplete) or a
  hex code. A missing argument gets an explanation. Discord decides whether a Unicode emoji is real: if adding the
  reaction fails, the new role is deleted again.
  The checks and a hold on the slot happen in one database step (`roles::reserve`), so two `/addrole`s sent at
  the same moment can't both get past the limit (#24). The hold becomes the real row once Discord has made the role,
  or is given back if anything fails. Holds left by a crash expire after 10 minutes.
- **`/removerole role`** (Manage Roles by default) deletes a role `/addrole` made, and only those. Deleting such a role in
  Discord's own settings tidies the list too.
- **Reacting** gives the role, removing the reaction takes it away. A message holds 20 roles (Discord's reaction
  limit), and later ones go in a new message. Emoji are matched by ID for server emoji (so renaming one is fine) and
  without the U+FE0F style selector for standard ones (❤ and ❤️ are the same).
- **Code:** `src/roles/mod.rs` is the rules, the message text and the tables (migration 2), tested without Discord.
  `src/roles/discord.rs` makes the calls, and `src/commands/roles.rs` holds the commands. The list never pings anyone:
  role mentions go out with mentions turned off.
- **Bot permissions:** Manage Roles, Manage Channels, Manage Messages, Add Reactions, Read Message History. It can
  only give roles below its own, and new roles start at the bottom.

## X links (#9)

Discord's own preview of an X post can't play video and shows one image. So when someone posts a link to a post
(x.com, twitter.com, www./mobile., `/status/` or `/i/web/status/`), the bot:

- **hides Discord's preview** of their message (suppressing embeds, which needs Manage Messages; their message stays),
- **replies with the post through fxtwitter** (`https://fxtwitter.com/<user>/status/<id>`), which Discord previews with
  playable video and every image. The reply pings no one. Up to 4 posts per message, each once.
- **adds a Translate button** when X marks the post as not English (`lang` from fxtwitter's free API; codes like
  `zxx`, `und` and `q*` mean there's no text to translate). Pressing it privately shows the English text from
  `api.fxtwitter.com/i/status/<id>/en` (X's own translator, through fxtwitter; no key). The button's ID holds the post
  number, so it keeps working after a restart.
- **leaves alone** links in `<...>` (the poster asked for no preview), links in `||spoilers||`, and links already
  through a fixer.

Nathan's call (Dec 16): rewriting the link comes first. A post built by the bot itself (Components V2 media gallery)
may come later, and translation was wanted before it. If fxtwitter's translation ever goes away, DeepL's free tier is
the fallback. Code: `src/x/mod.rs` (finding links, the reply, reading the API, tested with saved answers),
`src/x/discord.rs` (the calls).

## Instagram, TikTok, Reddit and Bluesky links (#35)

`src/embeds/`: the same as X links, for more sites. A link to a post gets Discord's preview hidden and a reply with
the link through a fixer site whose preview plays the video. No pings, up to 4 links a message, each once; links in
`<...>` or `||spoilers||` are left alone. Each fixer is one constant in `src/embeds/mod.rs`, checked on a real post
on Dec 16. Fixers come and go (Instagram's most of all), so when one stops working, swap its domain:

| Site | Links | Fixer |
| --- | --- | --- |
| Instagram | `/p/`, `/reel/`, `/reels/`, `/tv/` (also after an account name) | uuinstagram.com (kkinstagram.com links to the bare video instead) |
| TikTok | `/@name/video/ID`, `/@name/photo/ID`, `/t/CODE`, `vm.`/`vt.tiktok.com` short links | tnktok.com (FxTikTok) |
| Reddit | `/r/SUB/comments/ID…`, `/r/SUB/s/CODE` share links, the same under `/u/` | vxreddit.com |
| Bluesky | `/profile/NAME/post/ID` | fxbsky.app |

**Instagram is checked first (#101).** When uuinstagram can't get a post, it redirects to Instagram, and Discord shows
"Login • Instagram". So the bot looks at the page before replying: uuinstagram, once more 2 s later, then
kkinstagram. If none has the post, there's no reply and Discord's own preview stays. The other sites aren't checked.

X keeps its own handler (`src/x/`, with Translate), so a message with an X link and another site's link gets two
replies.

**Video quality (checked Dec 19, #49):** Instagram reels come through at their normal frame rate (the test reel: a
steady 30 fps, 720x1280), but at Instagram's lowest 720p quality level (`dash_baseline_1`, about 0.5 Mbit/s), so fast
motion can look blocky. That's the file Instagram hands every fixer: uuinstagram and kkinstagram serve the same one,
and vx/dd/ee/instagramez were down or gave no video. A better file would need Instagram's own API.

## Links and the AI (#49)

- **Replies to the bot's link posts don't summon the AI.** Discord pings the author on a reply by default, so a reply
  to the bot's fxtwitter or fixer post (people talking about the post) would count as a mention. A reply to a bot
  message that is nothing but fixed links gets an AI answer only if it @-mentions the bot in its text.
- **Tag the bot with a link and it reads the post.** Links in the question, and in the message it replies to (anyone's,
  the bot's link posts included), up to 4: X posts through fxtwitter's API (author, text, photo and video counts,
  a quoted post), the other sites through their fixer page's preview tags (author and caption or title; Reddit adds
  the poster, subreddit and votes). The fixers show those tags only to link-preview bots, so the bot fetches them with
  Discord's user agent. The AI gets each description (cut to 700 characters), is told it can't watch videos or see
  pictures and mustn't make up what a post shows, and is told which links couldn't be read. A bare @-mention in reply
  to a link asks what she thinks of it.

## AI (answering mentions)

- For now another model is asked first: see Venice below. This is what stays.
- **Gemini's free tier, never billed.** The key (`GEMINI_API_KEY`) comes from a Google project with no billing
  account, so there is nothing to charge. Past the quota Gemini returns errors, not bills. Free-tier prompts may be
  used by Google to improve its products, so server members should know that messages mentioning the bot go to Google.
- **Model:** `GEMINI_MODEL`, default `gemini-3.5-flash-lite`, at the model's own thinking default. Measured Dec 16
  with the real personality: Flash-Lite about 2 s a reply; gemini-3.6-flash 24 to 170 s on the free tier even with
  thinking off (Google's queue, not thinking), past the bot's 60 s timeout.
- **No ready-made replies in the instructions** (#88): with full example answers, she repeated them word for word in 6 of 12
  questions, and a rule against it didn't help. Every example now has a slot like `<your reply, one short sentence>`
  instead (a test checks that, also for new features), and `OWN_WORDS` in `src/mentions.rs` explains the slots: 0 of 12.
  `cargo test real_parroting -- --ignored --nocapture` counts it again.
- **Blocked by Google's filter** (#87): she says so in character, and with a picture sent along, suggests asking without
  it. The log has Google's reason and the number of pictures, never the question.
- **Out of usage:** Gemini's daily quota resets at midnight Pacific. When a 429 names the daily quota, the bot (as
  Hu Tao) says good night for the day, with the reset time (a Discord timestamp, shown in each reader's own zone) and makes
  no more calls until then. A 5xx (Google overloaded) is retried once after 2 s, which
  counts as a request too. A per-minute 429 isn't: it lasts longer. If it still fails she says, in character, to ask
  again in a minute. A 429 that names neither quota says a few minutes, without blocking the day. The log has the real
  reason ("AI: Gemini refused with HTTP ...") (#76). `GEMINI_DAILY_LIMIT`, when set, stops the bot by itself
  first. Pacific midnight is computed with the US daylight-saving rules (`src/ai/quota.rs`), no time-zone database.
- **Abuse:** up to 5 questions per person in any 60 seconds (#69); a reply can ping only the asker and up to
  3 people it was asked to (Pings); the reply fits Discord's 2,000 characters. A question can be as long as a Discord message.
- **Shape:** `ai::Model` is the one thing that calls out; `Ai::ask` holds the quota logic. Tests use a fake `Model`.

## Venice, for about 90 days (#104)

Nathan has a Venice (venice.ai) key with a daily allowance until about March 25, 2027. While it works, a model there
answers instead of Gemini, for everything that asks the AI, and she can look things up. **It's built to end by itself:**

- **Everything hangs on `VENICE_API_KEY`.** Without it nothing is different. It needs `GEMINI_API_KEY` too: Gemini, its key
  and its quota stay as they are, and Venice's answers don't use that quota.
- **Whenever Venice can't answer, Gemini gets the same question** (`src/ai/trial.rs`): past `VENICE_UNTIL`, over the day's
  budget, key refused, out of credit, blocked, too slow (25 s), or down. After a refused key or an empty allowance it's
  tried again every hour, after other trouble every minute. People see no error; the log says why.
- **The budget** (`VENICE_DAILY_USD`, default $8.50 a UTC day, of the key's $10) is counted by the bot from the tokens each reply reports and
  Venice's public prices. A restart carries on from the record (below). What was spent on a reply that never came isn't
  counted. The real limit is the key's own allowance.
- **The record** (#115, `src/usage.rs`): every request to Venice or Gemini adds a line of JSON to `usage.log` beside the
  database: time, model, kind, result, tokens and dollars, never who asked or what. The numbers come with the replies, so
  it costs nothing. A request given up on halfway leaves no line. At startup the day's spending is read back from it. Anyone
  can ask her about her usage, cost or budget (Nathan, Dec 31): only for a question with such a word (`asks`) are the totals
  for today, 7 days and all time put in her prompt, so other questions cost no more.
- **Looking things up** (`src/search.rs`): in a server she writes a hidden `SEARCH:` line, like `IMAGE:`. The bot searches
  through Venice (1 cent) and asks her again with the five pages found; up to two are named in small print. She's only told
  about it while Venice may be asked. The second answer is only shown, never acted on (no music, memory, pings): a web page
  could hold instructions. That second question leaves out her notes about the person.
- **Drawing** (#106, `src/draw.rs`): "@bot draw me a ghost running a tea shop", in a server. A hidden `DRAW:` line says
  what; the picture comes with her reply, without a label (Nathan, Dec 27). 15 a person and 100 for everyone a UTC
  day (in memory; Nathan, Dec 27: a few people may use them all up), changes included, and each counts against the budget.
  `VENICE_IMAGE_MODEL`, default `muse-image-2`: 2 cents, about 10 s; Nathan and friends picked it on Dec 27 from six
  models' drawings, without the names. Without Venice she says she can't draw and offers to look for a picture.
- **Changing pictures:** "put a wizard hat on him", with a picture or in reply to one, her own drawings included. A hidden
  `EDIT:` line, and the artist's sibling model (its name plus `-edit`, so pick an artist that has one). Same limits. The
  first picture is changed when there are several; a GIF becomes a still.
- **Kept out:** anything sexual, gory or hateful, or meant to humiliate someone. Real people may be drawn (#107), as a
  cartoon and never as a realistic photo, and photos with people in them may be changed (Nathan, Dec 27: it's a server of
  friends), but never the clothes or body of someone who looks under 18. She's told to turn those down; Venice's safe mode
  is always on, and a picture it blurs or flags is never posted. The first is only an instruction, so check it after changing
  the prompt or the model: `cargo test real_drawing -- --ignored --nocapture`, and `real_editing`.
- **Which model talks:** `VENICE_MODEL`. `cargo test real_brains -- --ignored --nocapture` puts the same 14 questions to several
  and writes `target/brains.md`, with the names at the end. Each thinks as little as it allows, for speed. Nathan picked
  `claude-sonnet-5-6` on Dec 27, without seeing the names: about 2 s and 0.44 cents an answer. `claude-opus-5-6` came close at
  twice the price; `kimi-k3-1-pro` once answered with a page of its own thinking, and `grok-4-7` took up to 28 s.
- **Where messages go:** to Venice instead of Google, and for "anonymized" models (Claude, GPT, Gemini) on to the maker,
  without saying who asked. Venice says it doesn't keep them.
- **Afterwards:** nothing has to be done. To tidy up: delete `src/ai/venice.rs`, `trial.rs`, `brains.rs`,
  `src/search.rs` and `src/draw.rs`, and what stops compiling. There's nothing in the database and no dependency of its own.

## Hosting

Runs on Nathan's TrueNAS home server as a container, deployed like Honed and Dailies (#13):

- **The image** (`Dockerfile`): compiled in a Rust stage, run from `gcr.io/distroless/cc-debian12:nonroot` (no shell,
  uid 65532). CI (`.github/workflows/test.yml`, job `image`) builds it on every PR and checks it runs read-only as
  nonroot and never prints the token. On `main` it's pushed as `ghcr.io/nandminc/discord-bot:<commit>`, and
  `publish` moves `:main` once the tests pass.
- **Deploys:** the server's deploy script pulls `:main`, restarts the bot and checks **`GET /health`**
  (`src/health.rs`): 200 while connected to Discord, 503 before that or after the connection drops, 404 for any
  other path. It listens on `HEALTH_PORT` (default 8080). The server publishes it on 127.0.0.1 only. A version
  that doesn't reach 200 within 2 minutes is rolled back.
- **Data:** the server mounts a folder at `/data` (the root is read-only), so `bot.db` survives updates. It is
  backed up with the rest of `pool2/apps` (nightly to pool1).
- **Secrets:** the server's `.env` holds `DISCORD_TOKEN` (and later `GEMINI_API_KEY`), put there by Nathan.
- **Restarts end nothing important** (no state in memory yet), but a restart drops the gateway connection for a few
  seconds.

## AI personality and mentions

`src/mentions.rs`:

- **Trigger:** a message that mentions the bot. A reply that pings the bot counts too, so people keep talking by
  replying.
- **One router for every mention** (`route`): `purge` as the first word is reserved for #10. A bare mention gets a
  hint, and anything else goes to the AI with other people's mentions turned into names.
- **Context:** the AI sees the channel's last 15 messages from the past hour (oldest first, each cut to 300
  characters, its own as "you"), then "<name> says to you: <text>". That's one Discord call per question (the
  bot needs Read Message History there; without it, it answers without context) and still one Gemini request.
  **So when someone mentions the bot, the channel's recent messages go to Google too**, on the free tier, where
  Google may use them: server members should know.
- **The personality** is `src/personality.txt`, plain text built into the bot (`include_str!`): edit it and rebuild.
  It must keep the "under 1,500 characters" rule (a test checks).
- **Cooldown:** up to 5 questions per person in any 60 seconds, by hand (poise's covers commands only). Quick
  follow-ups are normal, so only a sixth question inside the minute gets "Slow down!", with the wait until the
  oldest of the five is a minute old; a refused question isn't counted (#69, replaced a flat 10 s wait). The bot replies to the message and may
  ping the asker, and whoever they ask it to (Pings).

## Pictures (#73)

`src/pictures.rs`: pinged with pictures, or in reply to a message with some, the AI sees them (at most 4). Replying to
one of her answers shows her the pictures that answer was about, if that message is among the last 15. A bare
@-mention with a picture asks what she thinks of it.

- They come through Discord's image proxy as WebP, at most 1536 pixels on the longest side: smaller, and a GIF becomes a
  still, since Gemini can't read GIFs. They go to Gemini inside the request (`inlineData`), before the text.
- **Asked about a picture without sending one** ("what does that image say?"), she's shown the latest in the recent chat
  (at most an hour old). One the asker posted within the last 2 minutes, right before the ping, counts for any question.
  With none to see, she's told to say so: she used to call it "blurry".
- **Profile pictures:** a question about one ("what's my profile picture?", "rate @Matt's pfp") shows her the asker's,
  her own, or that of whoever is @-mentioned, with the server's own version first. For anyone else she's told she can't
  see it. She used to guess.
- One that can't be read is mentioned to the AI, so she says so instead of guessing.
- Not seen: videos, stickers, pictures from a link's preview, and pictures in the recent chat that nobody asks her about.
- **The pictures go to Google**, like the question. They're never stored by the bot.
- Checking a change: `PICTURE=some.png cargo test real_picture -- --ignored --nocapture`.

## The time somewhere (#90)

`/time Morocco` and "@bot what time is it in Morocco?" share `src/time.rs`. Models get time-zone sums and daylight
saving wrong, so the AI never works the time out: like `IMAGE:` and `PLAY:`, it writes its reply with `[TIME]` where
the time goes and a hidden line `TIME: Africa/Casablanca` (an IANA zone, or `UTC+5`). The bot computes the time with
the IANA database built into `jiff` and fills it in, like "9:00 PM on Tuesday". Several places get several
lines, filled in order; a time with no `[TIME]` for it is added at the end, and an unreadable zone says so. No place
means the asker's own zone (below). `/time` asks with only her personality and these instructions; without the AI (no key,
out of usage) it still answers plainly when the place is a zone, a city in a zone's name or an abbreviation like PST.
Tried with the real Gemini on Dec 22: right zone and `[TIME]` in all 12 questions (`real_time_questions`,
`real_time_command`).

**Each person's zone (#92).** `/timezone Calgary` saves a zone per person, the same in every server (SQLite
`time_zones`, migration 6; saved as the IANA name or `UTC+5:30`). A place the bot can't read alone (Calgary isn't in a
zone's name) is named by the AI, the same way as `/time`. For "what time is it?" with no place she writes `TIME: here`,
and the bot fills in the asker's zone; anyone who hasn't saved one gets America/Vancouver. An answer about another
place ends with `-# Your time:` and a Discord timestamp, which Discord shows in each reader's own zone.

**Times something happens (#92).** Asked to announce "league 10 mans at 6pm", she writes `[AT]` and a hidden line
`AT: 18:00` (a day before it if one was said: `today`, `tomorrow`, a weekday or `YYYY-MM-DD`; a zone after it if one was
named). The bot reads the time in the speaker's zone, or the one named, and puts a Discord timestamp: `<t:…:t>` (with
the date, `:f`, on another day) and how long until (`:R`). Everyone sees their own time. With no day, it's the next
time the clock shows it; a weekday already past today is next week's. A slot without its line says the time couldn't be
worked out instead of showing `[AT]`. Tried with the real Gemini on Dec 22: 10 of 11 `real_time_questions` and all 6
`real_time_command` right (Calgary as America/Edmonton). Once she wrote the slot without its line, so the rule now says
every `[AT]` needs one; once she misspelt the mark (`TUNE:`).

**The database must be current (#94).** BC (UTC−7) and Alberta (UTC−6) stopped changing their clocks after March 8,
2026, and Morocco moved to UTC+0 for good in September 2026: IANA tzdata 2026c. `chrono-tz` 0.10.4, its newest
release, still bundled 2025b, so Vancouver and Calgary were an hour off all winter. Zones now come from `jiff`'s bundled
database (`jiff-tzdb`; feature `tzdb-bundle-always`, so the host's own files don't matter); chrono does the rest. When
a place changes its clocks again, update `jiff` (`cargo update -p jiff-tzdb`) and check `alberta_and_bc_kept_summer_time`.

## Images from the web (#81)

`src/images/`: `/img red apples`, or "@bot show me a picture of apples" in a server, posts one picture with ◀ ▶ buttons
through up to 20. Matt's idea (Dec 21): free, and no card needed to sign up.

- **Where from:** Google Images through SerpApi, with a key (`SERPAPI_KEY`; its free plan is 250 searches a
  month). Without one, or when SerpApi fails or runs out, Openverse: no key, but openly licensed photos only and 10
  searches a day from one address. Google's own search API takes no new users and ends Jan 1 2027; Wikimedia Commons
  refused most searches when tried.
- **One search a request:** scrolling costs nothing, and fewer pictures would save nothing. A search takes SerpApi 1 to
  7 s; its light engine is usually faster than the full one, at the same price. `/img` waits 5 s between searches;
  mentions have their own limit.
- **How she knows:** a hidden `IMAGE:` line in the AI's answer, like `PLAY:` for music, so no extra Gemini request.
  Check a change with `cargo test real_picture_requests -- --ignored --nocapture`.
- **Adult pictures** are filtered by both services, always, and the AI is told to turn such requests down.
- **Pictures that don't load:** many sites refuse to have theirs shown elsewhere. Before showing one the bot asks its site
  for it, and shows the search's small copy if that fails.
- **Those links can lead anywhere**, and the bot runs in Nathan's home network, so that check only talks to public
  addresses, over https, redirects included (`Public` in `search.rs`).
- **Replies to the pictures don't summon her** (Matt, Dec 21), like replies to link posts, unless they @-mention her. Then
  she sees the picture that's showing. The message is recognised by the line under the picture (`is_footer`).
- **The buttons** work for anyone, for the last 200 searches, until the bot restarts.

## Pings (#79)

`src/pings.rs`: asked to ("ping Matt, dinner's ready"), she pings people and other bots in the server. The AI writes
`@Matt`, and the bot turns it into a real ping.

- **Who:** anyone in the conversation (the question, the message it replies to, the last 15), then the server's members as
  far as Discord shows them to the bot (in a big server, mostly those online). By server nickname, display name,
  username or first name. A name two people share goes to the one in the conversation, or to nobody.
- **Never @everyone, @here or roles:** a reply allows only the user IDs found, at most 3, whatever the AI writes.
- Song titles and other notes under her reply never ping.
- **Bots go back and forth** (`src/banter.rs`): asked to ping another bot, she starts an exchange, and she answers a bot that
  @-mentions her in its text (a bot's bare reply doesn't count), naming it back. Nathan's rule: **at most 5 messages each**,
  the first included. Each bot keeps its own count per channel and goes quiet at the limit, so it ends whatever the other
  does. Only a person sets off a new one, or 10 quiet minutes. 3 seconds between messages. A full exchange between two of
  her costs 10 Gemini requests.
- A bot gets only talk: no music, whitelist, memory or purge. When the AI can't answer, she's silent. Webhooks are never
  answered: purge posts its copies through one.
- **Names (#109):** "what's kyle's username?". She never sees the member list, so when a question names people in the
  server, the bot adds their nickname, display name and username to that question: 5 people at most, names of 3 letters or
  more, everyone who shares the name. Nothing is saved, and members can see it all themselves.
- Checking a change: `cargo test real_pings -- --ignored --nocapture`, `real_usernames`, or `real_banter` for two of her talking.

## Memory (#71)

`src/memory/`: what Hu Tao remembers, per server. Nathan's rules (Dec 21): on by default, she should feel smart and
never creepy, and there's no command and no "noted" message.

- **Familiarity:** the first and last day someone talked to her, and on how many of the last 30 days. With no memory
  of someone she's told not to say "nice to meet you", since they may have talked before she had a memory.
- **Facts:** short notes about a person: 2 for someone who talked to her on at most 3 of the last 30 days, 6 up to 9
  days, 15 for regulars (`room_for`). The oldest makes way. A note about something coming up has a last day.
- **The server:** up to 20 shared notes (traditions, events, in-jokes). Anyone can add one or have one forgotten.
- **How:** hidden `REMEMBER:`, `SERVER:` and `FORGET:` lines in the AI's normal answer, like `PLAY:` for music, so no
  extra Gemini request. Small models follow the examples in `instructions.txt` better than rules.
- **Checked in code, because the AI slips:** a note must share a word with what the person just said (she also sees
  the recent chat, and learning from that would be eavesdropping); no contact details; nothing when the message or note
  touches health, relationships and the like (`is_sensitive`); nothing is forgotten unless asked or replaced.
- **Who sees what:** the AI gets the notes of whoever is asking, never anyone else's, plus the server's.
- **"what do you know about me"** is answered by the AI from the notes. **"forget that ..."** picks a note; if the AI
  picks none, she says so instead of pretending. **"forget everything about me"**, **"don't remember me"** and **"you
  can remember me"** are done by the bot itself (`order`), so they work even when the AI is out of usage.
- **Where:** the bot's own SQLite, never a store at Google. The notes about the asker do go to Google with their question
  (the free tier may use them), one more reason to keep nothing sensitive. The server's backups keep a deleted note
  until they expire.
- **Checking a change:** `cargo test real_answers -- --ignored --nocapture` asks the real Gemini. Read the answers too.

## Minecraft whitelist (#77)

`src/whitelist.rs`: asked to whitelist someone, she sends the same request as the form on pacificfish.ca
(`POST https://api.pacificfish.ca/mc/request`, with that page as the `Origin`). Nathan's idea (Dec 21).

- **The site decides:** straight onto the whitelist when auto-add is on for the server, otherwise it waits for Nathan's
  approval. It also checks the account exists. Nothing about the server is in the bot.
- **How:** a hidden `WHITELIST:` line in the AI's answer. The name must be in what the person just said, or in their own
  notes (Memory), so the AI can't make one up. At most 3 names a message.
- **The note** under her reply is the site's own answer, so she can't claim more than happened, plus the address
  (mc.pacificfish.ca) unless it was refused.
- **Limits are the site's:** 3 requests per 10 minutes from one address. The whole bot shares that, and since it runs at
  Nathan's home, so do people using the form there.
- **A test bot sends real requests too.** `cargo test real_whitelist` (Gemini) and `real_site` send none that count.

## Summaries (#11)

`src/commands/summarize.rs`:

- **How far back:** `since` takes amounts like `30m`, `2h`, `1d` or `1h30m` or a time (#78): `5pm`,
  `5:30 pm`, `17:00`, `noon`, `yesterday 5pm`. Times are BC time (UTC-7 all year since 2026), since Discord doesn't tell a bot
  where someone is, and mean the last time the clock said that. The heading shows the start in the reader's own zone.
  At most **48 h and 250 messages**, the newest (Nathan's limits): the reply says when it was cut.
- **Without `since`** it covers what was said after the asker's own last message in the channel. If that's over 48 h or 250
  messages ago (or they never wrote here), it's everything
  within those limits (Nathan): they've been away.
- **Only the asker sees it** (ephemeral), and it pings no one. A 30 s cooldown per person.
- **It reads history in pages of 100** until it has passed the window's start, has 250, or the channel ends: at most
  3 Discord calls, then one Gemini request (the transcript: oldest first, `[name]: text`, each cut to 500
  characters). An empty window answers without asking Gemini.
- **A plain summarizer**, not the personality: bullets by topic, who said what, under 1,500 characters. It shares
  the daily allowance with mentions, so its "out of usage" message is the same (`Ai::try_ask`).
- **The channel's messages go to Google**, as with mentions.

## Purge (#10)

`src/purge/` (rules in `mod.rs`, Discord calls in `discord.rs`). **Reply to a message with `@bot purge`**: that
message and everything after it move into a new public thread.

- **The panel:** the bot posts a public "Purge from here? [Open]" (a mention can't get an ephemeral answer). Open
  shows the caller, privately, the first and last message with ◀ ▶ buttons for each end, and Move / Cancel. The
  start can move back up to 10 messages before the replied-to one. The panel lasts 15 minutes.
- **Who and how many (Matt):** only members with **Manage Messages**, checked on Open and again on Move; at most
  **100 messages** a purge.
- **Copy, then delete:** a webhook (made for the purge, deleted after) re-posts each message in the thread under the
  author's server name and picture, without pinging anyone. Attachments are uploaded again, bots' embeds are kept,
  people's link previews come back from the links. Times, reactions and reply links are lost. **Copying stops at the
  first failure and then nothing is deleted** (a file that can't be downloaded counts). Forwarded messages, polls
  (#96) and messages with a file over 10 MiB (a bot's upload limit; #100) can't be copied, so they stay where they
  are. Once all are copied, messages under 14 days old are bulk-deleted, older ones one by one, and the `@bot purge`
  goes too. The channel gets no message about it: Discord's own "started a thread" line is enough (#75).
- **The thread's title** comes from the AI, which reads the moved messages (so their text goes to Google; one Gemini
  request a purge). If it's out of usage or takes over 10 s, the thread is named after the first message, with names
  instead of mentions.
- **The bot needs** Manage Messages, Manage Webhooks, Create Public Threads, Send Messages in Threads and Read
  Message History. It doesn't work inside a thread.

## /yagoodle: Yagoodle as a Discord Activity (#12, plan)

**Feasible, in three steps.** Discord's `/wordle` is an *Activity*: a web page Discord shows inside a call or
channel, loaded through Discord's own proxy. Yagoodle (Matt's, github.com/EassunKim/yagoodle) is already a web page:
an Express server plus plain JavaScript that calls its own server by relative paths (`/api/...`) and keeps progress
in the browser. That is the easy case. The work is mostly Discord settings and small changes in Yagoodle, not this
bot.

How it fits together, from Discord's docs (checked Dec 17, 2026, docs.discord.com/developers/activities):

- **One application.** The Activity belongs to the bot's own Discord application ("Enable Activities" in the
  Developer Portal). Discord then adds an **Entry Point command**, named "Launch" by default. It can be renamed to
  `yagoodle` (Edit Global Application Command). Its handler `DISCORD_LAUNCH_ACTIVITY` makes Discord open the
  Activity and post a message in the channel by itself, so the bot needs no code to launch it.
- **Everything goes through Discord's proxy.** The Activity is served at `https://<application id>.discordsays.com`.
  Portal > Activities > URL Mappings maps `/` to `yagoodle.pacificfish.ca`, so Yagoodle's relative `/api/...` calls
  work as they are. Any other host is **blocked by Discord's Content-Security-Policy** unless it has its own mapping.
  Yagoodle uses two: Google Fonts (`fonts.googleapis.com`, `fonts.gstatic.com`) and the Supabase storage host its
  talent pictures come from (`*.supabase.co`, in `db/images.sql`).
- **No sign-in needed to play.** `new DiscordSDK(clientId)` and `await discordSdk.ready()` are enough to run.
  Discord sign-in (OAuth, with the application's client secret on a server) is only needed to know *who* is playing.
- **Yagoodle sends no frame-blocking headers** (checked Dec 17: no `X-Frame-Options` or `frame-ancestors`), so
  Discord can show it as it is.
- **Platforms:** desktop and web by default. iOS and Android are switched on per platform in Portal > Activities >
  Settings.

### Step 0: keep the bot starting (this repo, before Activities are switched on)

The bot registers its slash commands at every start by **replacing the whole global list** (poise's
`register_globally`, a bulk overwrite). Once Activities are on, that list also holds the Entry Point command, which
this bot doesn't define. Discord's docs don't say what a bulk overwrite without it does. Developers report that
Discord refuses it, and either outcome is bad:

- **Refused:** setup stops, `/health` never reaches 200, and every deploy rolls back.
- **Accepted:** the overwrite deletes the Entry Point command, and `/yagoodle` with it.

So, first: registration reads the existing global commands and keeps any Entry Point command (type 4) in the list it
sends, or registers command by command. Serenity 0.12 may have no type for it, so that request may need raw JSON.
Test it on a **dev application** with Activities on before touching the server's.

**Built (#32):** `src/register.rs` reads the global commands and sends the bot's own list plus any Entry Point
command already there (its `id`, `type`, `handler` and the rest, without read-only fields). Without Activities the
list is just the bot's, as before. Still to check live: a dev application with Activities on.

### Step 1: play Yagoodle inside Discord, alone (mostly Yagoodle's repo)

- **Portal (the server's application):** Enable Activities. URL mappings: `/` → `yagoodle.pacificfish.ca`,
  `/supabase` → the Supabase storage host. Rename "Launch" to `yagoodle`. Turn on iOS and Android once the layout is
  checked there.
- **Yagoodle:**
  - Load the Embedded App SDK and call `ready()`, only when running inside Discord. Discord adds a `frame_id` query
    parameter, so the website itself stays unchanged. Yagoodle has no bundler, so the SDK's ES-module build would be
    copied into `public/js`.
  - Serve its font itself (M PLUS Rounded 1c, `woff2` files in `public/`) instead of from Google. CSS loads the font
    files, and the SDK's `patchUrlMappings` only rewrites `fetch`, `XMLHttpRequest` and `WebSocket`, so a mapped Google
    Fonts path would still miss them.
  - In Discord, rewrite talent picture addresses from `https://<host>.supabase.co/...` to `/supabase/...`.
- **Progress:** inside Discord the page's origin is `discordsays.com`, so its browser storage is separate from the
  website's, and each person's streak in Discord starts fresh. That's acceptable for step 1.
- **Done when:** `/yagoodle` opens the game in a test server's channel, and a full game plays on desktop with no
  blocked requests in the browser console.

### Step 2: the channel plays together (later; needs Discord sign-in)

As with Wordle, the launch message would show who has played and their results. This needs Discord sign-in (the
`identify` scope, with the client secret on Yagoodle's server to exchange the code) and a table of results per
channel and day in Yagoodle's database. That table fits Matt's goal for Yagoodle, practising database design. The
bot could also post a daily summary in the channel. To be planned once step 1 works.

### Open questions

- **Who can launch it?** The docs say launching a *non-distributed* Activity is limited to the app's developer team.
  Check what "distributed" takes for an app used in a few private servers before promising it to friends.
- **Which application?** The server's application, which also runs the bot, keeps `/yagoodle` beside the bot's
  commands. A separate application just for the Activity avoids step 0 entirely.

## Testing

Tests never talk to the real Discord, and CI holds no token (CLAUDE.md). So:

- a command's logic lives in a plain function (`ping::reply`) that is tested directly. The `#[poise::command]`
  function around it only passes data between Discord and that function, and stays thin.
- `commands::tests` checks every command against Discord's rules for names and descriptions, so a bad command
  fails in CI instead of breaking registration at startup.

## Open questions

- Several characters to switch between (built in, or made by members and kept in storage, #7).

## Music (#51)

`/play` takes a song's name or a link (YouTube, YouTube Music, or Spotify: a song, album or playlist). The bot joins
the voice channel of whoever asked and plays it there. Decided with Nathan (Dec 19):

- **The sound always comes from YouTube**, through the `yt-dlp` program. Spotify doesn't allow streaming its audio, so
  a Spotify link only says which songs to play. Nathan knows this is against YouTube's terms, and that YouTube can
  block the server's address or break it at any time.
- **Nobody is signed in**, to either. Private playlists and age-restricted songs don't work. Please don't add an
  account's cookies: they're the keys to a whole Google account, and YouTube may suspend it.
- **The album version, not the music video** (#83): videos can have breaks and intros, and their own loudness. A name
  is looked for on YouTube Music's songs and on YouTube at once, and the song is taken when it's what was typed (all the
  words are in its names, or YouTube's first answer is a video of it) and no other version was asked for ("live",
  "remix", "1 hour"). Otherwise it's YouTube's first answer, as before. Spotify songs work the same, by name, artist,
  version and length. A YouTube link plays exactly that video. The rules: `is_asked` and `is_same` in `src/music/mod.rs`.
  It adds one lookup, about 2 s, to `/play` with a name.
- **Spotify links** are read from Spotify's public embed page, since its API needs a Premium owner.
- **Which upload:** the first of five search results within 5 s of the song's length, or else the closest. YouTube's
  first answer is often a TV performance.
- **Links are never passed on.** `music::parse` takes only the ID out of a link, from a fixed list of sites, so nobody
  can make the bot fetch some other address. `yt-dlp` runs without the bot's token and keys in its environment.
- **Who controls it:** anyone in the same call. At most 100 songs a link and 200 waiting. The queue is saved after
  every change (`music_sessions`), so after a restart the bot joins again and carries on, if it was gone for less than 10
  minutes and someone is still in the call. The song goes on up to about 10 s before where it was
  (`src/music/position.rs`), or starts over if the place can't be found; what ⏮ could go back to is lost.
- **The player message** names the song and the next one, with ⏮ ⏯ ⏭ buttons for anyone in the call. Each new song
  posts it again at the bottom of the chat and removes the old one; it goes away when the bot leaves. ⏮ goes back one
  song (the first starts over), through the last 50. The last 5 songs stay fetched, so going back is instant.
- **Loop** (off by default; #113): a button on the player starts the song again each time it ends, keeping the same player
  message. It's about that one song, so going to another (⏭, ⏮, a new queue, a failure, `/listen`) switches it off. It's
  saved for a restart.
- **The chat stays tidy:** a new reply removes the one before; a new song's player removes the old player and the
  replies. "Couldn't play" stays until the next reply. Leaving the call or restarting removes them all, so their IDs are
  in the database (`music_messages`). Only the bot's own music messages are ever deleted.
- **The sound:** `/eq` picks a preset for the server, until the bot leaves. `tuned` is the normal one, set by Matt's ear
  (`src/music/eq.txt`); `none` is the original at about the same loudness; `phonk` (`phonk.txt`, far too much bass) works
  but isn't suggested, since Nathan wants it hidden. The files are in Equalizer APO's format. They also set the level,
  about 30 dB under the original, so that 100% is a comfortable user volume (before, people turned the bot down to about
  30%). A test bot follows `eq.txt` as it's saved, so it's tuned while music plays. The equalizer wraps each song's
  decoder (`eq.rs`), so the sound is always decoded and encoded again instead of passed on. If it sounds hollow to
  someone, ask about Discord's spatial audio first.
- **Songs are about equally loud** (Matt, Dec 21; `loudness.rs`): before a song plays, five pieces of 8 s or more from all
  over it are measured like streaming services do (LUFS), and the whole song gets one gain, at most 12 dB up or down.
  Quiet and loud parts within a song stay as they are. It takes about 1 to 1.5 s, done early for the next song. If it can't
  be measured within 4 s (or the file isn't WebM), the song plays as it comes. `eq.txt` still sets the overall level.
- **In plain words:** "@bot play some songs by Polyphia" or "add RIP to the q". The AI that answers mentions names the
  songs on hidden `PLAY:` lines in the same answer (`src/music/wish.rs`), so it costs no extra request and works with any
  AI. It sees the recent messages and the queue, so short names make sense. At most 10 songs a message, or a link. A
  `QUEUE:` line replaces or clears the queue; nothing is taken away until a new song has been found. The AI
  doesn't guess artists: a title alone is looked for among YouTube Music's songs, then on YouTube. The
  note under the reply comes from the bot, not the AI: it names what was really found and added.
- **Ducking** (off by default): the music goes down to about 40% while someone talks. Switched with a button on the player
  or `/play`'s `duck` option, until the bot leaves. The numbers are in `src/music/duck.txt`, which a test bot follows as
  it's saved. **The bot can't hear what's said:** it only sees who sends packets and how big they are, and never decrypts
  them (`DecodeMode::Pass`). That also avoids songbird's open bug with receiving encrypted sound (its #310). While it's
  off the bot is deafened and gets nothing.
  The size tells a voice from a keyboard or a chair, since Discord spends far more data on a voice (`duck.rs` has what was
  measured); how big depends on the channel's bitrate, and only 64 kbps was measured. Smaller sound counts after 2 s, for
  phones and soft voices, and stops counting after 25 s without a pause: that's a microphone left open. Another bot
  playing sound counts as a person too.
- **It leaves** after 3 minutes with nothing to play, or 30 s with nobody listening. Three failures in a row empty the
  queue.
- **The next song is fetched while one plays**, not earlier, because YouTube's addresses expire. The first song takes
  about 10 s: YouTube refuses a music video's sound (403) until an ad's length (5 s) after the lookup, and `yt-dlp`
  says until when (`available_at`).
- **songbird** does the voice part, including the end-to-end encryption Discord requires in calls (DAVE).
- **The image** carries Python, `yt-dlp` and Deno (YouTube's page needs JavaScript run). The container needs about
  512 MB and an in-memory `/tmp`. When `/play` starts failing for everything, raise the two versions in the
  `Dockerfile`.

- **`/listen [user]`** follows what someone in the same call is playing (yourself by default), from their Discord
  status: Spotify only, once it's connected to Discord. YouTube Music never shows in a Discord status by itself; following
  it through the PreMiD extension was tried and dropped (Dec 20: unreliable, and asking friends to install an extension
  was too much), so YouTube Music listeners use `/play` with links. When no music is found, the log says what the status held, not the titles.
  It needs the **Presence intent** switched on in the developer portal, or Discord refuses the connection. If they skip,
  the bot switches at once. If their song simply ended, the bot finishes its own copy first, since it runs some seconds
  behind. It pauses and resumes with them (after 2 s, since a status can drop out for a moment). They choose the songs,
  so the player only has the ducking button then, and `/skip`, `/pause` and `/resume` say so. It ends with `/play`, `/stop`, or when they leave the call.

## Test bots

Matt and Nathan each run their own test bot from their own PC, both in one private test server (Nathan, Dec 19). Two PCs
can't share one bot: both would be signed in as it and handle every command twice. Each person's token stays in their
own `.env`; neither has the other's or the live bot's. `tools/dev.mjs` starts it, refuses to run without a test server
(so commands never register everywhere), and keeps `yt-dlp` at the live bot's version. Finished work still goes through a
PR; the server's image is only ever built by CI.
