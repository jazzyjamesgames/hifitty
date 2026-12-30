# hifitty

A music player for your Plex Media Server that runs in a terminal. It works in
ordinary terminal windows and on the plain Linux console (TTY), without a desktop.

![The queue, with the album cover beside it](docs/queue.png)

- Play or shuffle a whole playlist or album with one key.
- Search songs, albums and artists, and jump to any song in the queue.
- Gapless playback.
- Upcoming songs are downloaded ahead of time, and the current song always comes first.
- Album covers, with colours taken from the cover, even on the 16-colour console.
- The layout adapts to the size of the terminal.

![The now-playing screen](docs/playing.png)

The pictures show the Linux console, with made-up songs.

## Install

hifitty runs on Linux. With [Homebrew](https://brew.sh), on 64-bit PCs and 64-bit ARM:

    brew install jazzyjamesgames/tap/hifitty

Or get a file from the [latest release](https://github.com/jazzyjamesgames/hifitty/releases/latest):

- **Any distribution:** most PCs need the file ending in `x86_64-linux.tar.gz`. There are also
  files for 32-bit PCs, ARM and PowerPC. Unpack it and run `./hifitty` inside. It needs glibc
  2.35 or newer (Debian 12, Ubuntu 22.04) and the ALSA library (`libasound.so.2`).
- **Arch Linux:** install the `.pkg.tar.zst` file with `sudo pacman -U`.

If there is no sound on a system with PipeWire or PulseAudio, install its ALSA plugin:
`pipewire-alsa`, or `libasound2-plugins` (Debian, Ubuntu), `alsa-plugins-pulseaudio`
(Fedora) or `pulseaudio-alsa` (Arch Linux).

## Build it yourself

You need Linux, a recent [Rust](https://rustup.rs), a C compiler, `pkg-config` and the ALSA
development files:

| System | Packages |
|---|---|
| Debian, Ubuntu | `build-essential pkg-config libasound2-dev` |
| Fedora | `gcc pkgconf-pkg-config alsa-lib-devel` |
| Arch Linux | `base-devel alsa-lib` |

Then, in this folder:

    cargo build --release
    ./target/release/hifitty

`packaging/build-all.sh` builds and tests for x86-64, 32-bit x86, ARM and PowerPC in a
container. x86-64 is the main target.

## Use

The first start shows a code to enter at <https://plex.tv/link>. `hifitty --help` lists
the options.

| Key | Action |
|---|---|
| `1` to `5`, `Tab` | Switch screens |
| `/` | Search, or filter albums |
| `Enter` | Open, or play the song |
| `P` / `S` | Play / shuffle the whole playlist or album |
| `A` | Play the album this song is on |
| `a` / `e` | Add to the end of the queue / play next |
| `d`, `J`, `K` | Queue: remove, move down, move up |
| `c` | Queue: go to the current song |
| `Space` | Play or pause |
| `Left` / `Right` | Previous / next song |
| `,` / `.` | Seek back / forward 10 seconds |
| `+` / `-` | Volume |
| `s` / `r` | Shuffle on or off / repeat mode |
| `F5` | Reload playlists and albums |
| `?` | Show the keys |
| `q` | Quit |

## Settings

Settings are in `~/.config/hifitty/config.json`. That file holds your Plex sign-in, so do
not share it. `hifitty --sign-out` removes the sign-in from it.

- `ahead_songs`: how many upcoming songs to download (10).
- `ahead_mb`: how much memory downloaded songs may use, in MB (512).

Environment variables:

- `HIFITTY_SERVER` and `HIFITTY_TOKEN`: use this server and token instead of signing in.
- `HIFITTY_SOUND_MS`: how much sound to keep ready, in milliseconds (170). Raise it if a slow
  computer crackles.
- `HIFITTY_SOUND_16BIT=1`: send 16-bit sound, which is less work for a slow computer.
- `HIFITTY_NO_HALF_BLOCKS=1`: draw covers without half-block characters. hifitty checks the
  console's font by itself, but it cannot do that over SSH.

## Fonts

`hifitty --font` suggests a font for the terminal you are in and your language, chosen from
the fonts already installed.

On the Linux console, hifitty also says at the start, and in the help (`?`), when a better font
is installed. Many console fonts, including most of Debian's, lack the half blocks used for
sharp covers. hifitty then draws covers with half the detail. For example,
`Vietnamese-Terminus16` has them on Debian, along with the Western European letters.
hifitty never changes the font itself.

## License

GPL-3.0-only; see [LICENSE](LICENSE).

hifitty is not made or endorsed by Plex. Plex is a trademark of Plex, Inc.
