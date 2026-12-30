class Hifitty < Formula
  desc "Terminal music player for Plex, with gapless playback and album art"
  homepage "https://github.com/jazzyjamesgames/hifitty"
  version "0.1.0"
  license "GPL-3.0-only"

  depends_on :linux

  on_intel do
    url "https://github.com/jazzyjamesgames/hifitty/releases/download/v0.1.0/hifitty-0.1.0-x86_64-linux.tar.gz"
    sha256 "d6c58282700c32fefab1acad89310dd80b6654219892918fcef5433ec4554917"
  end

  on_arm do
    url "https://github.com/jazzyjamesgames/hifitty/releases/download/v0.1.0/hifitty-0.1.0-aarch64-linux.tar.gz"
    sha256 "ddb1d4f31498acbac42105b52e764a3bed94b63e85c16b199b631faf4df5a01c"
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
