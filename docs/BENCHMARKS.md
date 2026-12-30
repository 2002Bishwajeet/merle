# Benchmarks

How fast Merle's own parts are, and how much memory it holds next to Thunderbird. Everything here runs from this repository, against generated mail.

The two kinds of number don't mix. The speed benchmarks time Merle's code from the inside, so they tell whether a change made it slower, and no other mail client can be read that way. The memory comparison looks at the running programs from the outside, the same way for each.

## Speed

### Method

[Criterion](https://criterion-rs.github.io/book/) runs each benchmark 100 times (the sync 10 times) after warming up, and compares it with the last run on the same computer.

| Benchmark | What it times | Command |
|---|---|---|
| `parse/1000_messages` | the MIME parser on 1,000 messages: the 58 of the fixture (`scripts/fixture/corpus/`) over and over | `cargo bench -p mail-mime --bench parse` |
| `search_10000/…`, `search_100000/…` | one search over that many messages of random words, with the 50 best matches read from the store | `cargo bench -p mail-store --bench search` |
| `sync/2000_envelopes` | a first sync of 2,000 messages into an empty store: what the list shows of each, without the bodies. The server is the fixture on the same computer, so podman has to be installed | `cargo bench -p mail-store --bench fixture_envelopes` |
| `scroll/10000_messages` | one frame of the window while a list of 10,000 messages scrolls by 120 px a frame | `cargo bench -p app --bench scroll` |

- They build with the `bench` profile: release without link-time optimisation.
- The scroll benchmark runs in GPUI's test window. A frame there reads the rows from the store, lays them out and paints them into a scene, all on the UI thread. It measures text with stand-in glyphs and no GPU draws the scene, so a real frame takes longer.
- In CI the tests named `perf_*` hold searching and listing to a time limit, on every change.

### Machine

- **Laptop:** AMD Ryzen 5 4600HS, 16 GB, CachyOS with Linux 7.3.9. Builds were running next to the benchmarks, so an idle one is faster.
- **CI runner:** a GitHub-hosted `ubuntu-24.04` runner with an Intel Xeon 6975P-C.

### Results

Taken on 29 December 2026 with Rust 1.100. The time is Criterion's estimate, with its 95% confidence interval.

| Benchmark | Machine | Time |
|---|---|---|
| `parse/1000_messages` | laptop | 5.29 ms (5.23–5.35), 94 MiB/s |
| `search_10000/word_in_every_message` | laptop | 11.2 ms (10.9–11.5) |
| `search_10000/filter_alone` | laptop | 14.2 ms (14.0–14.5) |
| `search_10000/negated_word` | laptop | 15.8 ms (15.5–16.0) |
| `search_10000/sender_and_either_word` | laptop | 0.57 ms (0.56–0.58) |
| `search_10000/three_words` | laptop | 0.62 ms (0.61–0.63) |
| `search_100000/word_in_every_message` | laptop | 146 ms (141–151) |
| `search_100000/filter_alone` | laptop | 208 ms (204–213) |
| `search_100000/negated_word` | laptop | 225 ms (222–229) |
| `search_100000/sender_and_either_word` | laptop | 15.7 ms (15.6–15.9) |
| `search_100000/three_words` | laptop | 5.4 ms (5.3–5.5) |
| `sync/2000_envelopes` | laptop | 295 ms (250–339) |
| `scroll/10000_messages` | CI runner | 3.35 ms (3.35–3.35) a frame |

The spec asks for searches under 50 ms on 10,000 messages and for 60 frames a second, which leaves 16.7 ms a frame. On 100,000 messages the three that match nearly every message take three to five times the 50 ms.

## Memory

### Method

`scripts/bench/rss.sh` measures Merle and, when it is installed, Thunderbird, with the same account on the same computer: the fixture's bob, with 10,000 generated messages in his Inbox. For each client it

1. starts it on an empty profile, adds the account and waits for the first sync to end;
2. starts it again and leaves it alone for five minutes, its window open;
3. waits until it has used almost no CPU for 10 seconds (Thunderbird indexes the mail for over five minutes after a start);
4. reads it and all its child processes with `scripts/rss.sh --gpu`;
5. repeats steps 2 to 4 until there are five runs, and prints their median, lowest and highest.

It reports these numbers for each client:

- **PSS**, the headline: the memory in use, with what is shared with other programs divided between them.
- **Private**: what closing the program frees.
- **RSS**: as PSS, but with all that is shared counted in full, so it says more about the libraries on the system than about the program.
- **GPU memory**: what the graphics driver reports, on top of the others. It says 0 when the driver reports none, as NVIDIA's own does.

Both keep their default settings, except that Thunderbird's start page, a web page, is off, and its first-run questions are answered. Merle is a release build with its headless driver, which only adds a way to click through the account setup.

Building it takes more than 6 GB of free memory. With less the build is killed, so set `CARGO_PROFILE_RELEASE_LTO=thin`, or give the script a driver build made elsewhere with `MERLE=<path>`. With thin link-time optimisation 4.4 GB was enough and 3 GB wasn't. It makes a slightly different program, so say so next to its numbers.

Before a number counts:

- It has to come from a real desktop. Without one the script uses Xvfb and Mesa's software renderer, and the last column says so. Such numbers compare two builds of Merle, not Merle with anything else.
- Memory has to be free. A computer short of it takes program code and swapped pages away, and the readings come out too low. The script fails when a program was swapped out in any run, and its table doesn't count. It can't see program code that was taken away: a run far below the others is a sign of it, and then the table doesn't count either.
- Nothing else may be running, and nobody may use the computer meanwhile. The whole script takes about an hour and a half.
- Numbers from different systems, graphics cards or settings go in tables of their own.
- Name every graphics card in the computer, not only the one Merle draws with. A Merle older than #915 loads the drivers of all of them, which made 58 MB of difference on the laptop below.

### On a computer with a GPU

#### Machine

A laptop with an AMD Ryzen 5 4600HS and 16 GB, running CachyOS with Linux 7.3.9 and KDE on Wayland. Merle draws on its Radeon graphics (Mesa 26.3.2). An NVIDIA card (driver 620.85.02) sits beside it.

#### Results

Taken on 30 December 2026 on the desktop, with nothing else running. Merle was built from commit 5acfed0d with thin link-time optimisation. That is before #915, since which Merle loads only the driver of the card it draws with, and there is no reading after it yet. Thunderbird wasn't installed.

The script as it comes, with five minutes of rest before each reading: the median of five runs, with the lowest and highest.

| Client | Runs | PSS, MB | Private, MB | RSS, MB | GPU memory, MB | Software renderer |
|---|---|---|---|---|---|---|
| merle 0.2.0-alpha.4 | 5 | 135 (133-136) | 134 (132-134) | 140 (137-140) | 15 | not in use |

Of the 135 MB, 89 is graphics driver code, 26 the heap, 9 Merle's own binary and 11 everything else. At rest Merle used 0.006% of one core. The spec asks for under 100 MB, and this reading is over it.

One more run let the same build load only the Radeon driver, with `VK_DRIVER_FILES=/usr/share/vulkan/icd.d/radeon_icd.json RUNS=1 REST=100`. It is a single run after 100 seconds of rest, so it doesn't compare with the table above, and it isn't what that build takes on this computer with its default settings.

| Client | Runs | PSS, MB | Private, MB | RSS, MB | GPU memory, MB | Software renderer |
|---|---|---|---|---|---|---|
| merle 0.2.0-alpha.4, Radeon driver only | 1 | 64 | 63 | 68 | 15 | not in use |

Here the driver code was 31 MB instead of 89. The other 58 MB are the drivers of the card Merle doesn't draw with.

### With the software renderer

#### Machine

A GitHub-hosted `ubuntu-24.04` runner with an Intel Xeon Platinum 8573C, nothing else on it and no GPU, so Merle draws with Mesa's software renderer (lavapipe). That renderer's code and buffers are part of the numbers.

#### Results

Taken on 29 December 2026, on an older build than the one above: the median of five runs, with the lowest and highest.

| Client | Runs | PSS, MB | Private, MB | RSS, MB | GPU memory, MB | Software renderer |
|---|---|---|---|---|---|---|
| merle 0.2.0-alpha.4 | 5 | 130 (129-131) | 129 (128-130) | 135 (135-136) | 0 | in use |

### Next to Thunderbird

To fill from a run on a computer with a GPU, with the table the script prints. It needs `thunderbird` on the path.

Computer, graphics driver, system and date: …

| Client | Runs | PSS, MB | Private, MB | RSS, MB | GPU memory, MB | Software renderer |
|---|---|---|---|---|---|---|
| Merle | | | | | | |
| Thunderbird | | | | | | |
