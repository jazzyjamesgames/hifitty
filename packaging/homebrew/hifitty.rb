class Hifitty < Formula
  desc "Terminal music player for Plex, with gapless playback and album art"
  homepage "https://github.com/jazzyjamesgames/hifitty"
  version "0.1.0-1"
  license "GPL-3.0-only"

  depends_on :linux

  on_intel do
    url "https://github.com/jazzyjamesgames/hifitty/releases/download/v0.1.0-1/hifitty-0.1.0-1-x86_64-linux.tar.gz"
    sha256 "7038fbee3bce04853143ba1aed87987d6cbcf1f8d23eeb1ab68922028d9ebc9e"
  end

  on_arm do
    url "https://github.com/jazzyjamesgames/hifitty/releases/download/v0.1.0-1/hifitty-0.1.0-1-aarch64-linux.tar.gz"
    sha256 "ff45f8061553c22801aad56748c3acdff2c5928809ff08a4d13a66a44d654a66"
  end

  # A ready-made program that uses the system's own ALSA library, because Homebrew's
  # does not know about the system's PipeWire or PulseAudio.
  def install
    bin.install "hifitty"
    doc.install "THIRD-PARTY-LICENSES.txt"
  end

  def caveats
    <<~EOS
      hifitty needs your system's ALSA library (libasound.so.2), which most desktops have.
      If there is no sound, install pipewire-alsa or the ALSA plugin for PulseAudio.
    EOS
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/hifitty --version")
  end
end
