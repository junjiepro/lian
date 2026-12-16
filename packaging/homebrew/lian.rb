# Release template: assemble-release.mjs render-packages fills verified headless versions/hashes.
class Lian < Formula
  desc "Local-first task and agent status hub"
  homepage "https://github.com/junjiepro/lian"
  version "0.1.1"
  license "Apache-2.0"

  on_macos do
    on_intel do
      url "https://github.com/junjiepro/lian/releases/download/v#{version}/lian-headless-v#{version}-x86_64-apple-darwin.tar.gz"
      sha256 "RELEASE_SHA256_X86_64_APPLE_DARWIN"
    end
    on_arm do
      url "https://github.com/junjiepro/lian/releases/download/v#{version}/lian-headless-v#{version}-aarch64-apple-darwin.tar.gz"
      sha256 "RELEASE_SHA256_AARCH64_APPLE_DARWIN"
    end
  end

  on_linux do
    on_intel do
      url "https://github.com/junjiepro/lian/releases/download/v#{version}/lian-headless-v#{version}-x86_64-unknown-linux-gnu.tar.gz"
      sha256 "RELEASE_SHA256_X86_64_UNKNOWN_LINUX_GNU"
    end
    on_arm do
      url "https://github.com/junjiepro/lian/releases/download/v#{version}/lian-headless-v#{version}-aarch64-unknown-linux-gnu.tar.gz"
      sha256 "RELEASE_SHA256_AARCH64_UNKNOWN_LINUX_GNU"
    end
  end

  def install
    bin.install "lian", "liand"
    pkgshare.install "plugins", "spaces"
    (pkgshare/".lian-manager").write "homebrew\n"
  end

  service do
    run [opt_bin/"liand"]
    keep_alive true
    working_dir opt_pkgshare
    log_path var/"log/liand.log"
    error_log_path var/"log/liand.log"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/lian --version")
  end
end
