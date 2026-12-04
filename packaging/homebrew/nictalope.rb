# typed: strict
# frozen_string_literal: true

# Cask de Homebrew para nictalope. La copia que se instala vive en el tap
# Santiago1916/homebrew-tap (Casks/nictalope.rb); el job «Actualizar el tap» de
# .github/workflows/build-release.yml le pone `version` y `sha256` en cada release.
#
#   brew install --cask santiago1916/tap/nictalope
cask "nictalope" do
  version "0.8.0"
  sha256 "610163b3c58f0e51bfaff86732ebe5587c3ad45e8c3d1408fbccc2b5913fc6eb"

  url "https://github.com/Santiago1916/nictalope/releases/download/v#{version}/nictalope-v#{version}-macos-universal.zip"
  name "nictalope"
  desc "Terminal for AI coding agents with live session status and approvals"
  homepage "https://github.com/Santiago1916/nictalope"

  livecheck do
    url :url
    strategy :github_latest
  end

  app "nictalope.app"
  binary "#{appdir}/nictalope.app/Contents/MacOS/nictalope"

  zap trash: [
    "~/.config/nictalope",
    "~/Library/Application Support/nictalope",
  ]

  # Mientras el release no esté notarizado por Apple, macOS bloquea la app la
  # primera vez. Se quita cuando el release llegue firmado con Developer ID.
  caveats <<~EOS
    nictalope is not notarized by Apple yet. If macOS blocks it on first launch, run:
      xattr -dr com.apple.quarantine #{appdir}/nictalope.app
  EOS
end
