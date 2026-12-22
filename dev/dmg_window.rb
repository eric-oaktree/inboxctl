# frozen_string_literal: true

# ruby dev/dmg_window.rb STAGING WIDTH HEIGHT
#
# Writes the .DS_Store of the disk image staged in STAGING: the window it
# opens to, WIDTH by HEIGHT points, the artwork behind it and where the two
# icons sit. `task dmg` runs this. Finder would write the same file, but only
# from a login session, which a runner has no claim to.

require_relative "dsstore"

APP_NAME = "inboxctl"

# The window is sized to the artwork, so the picture is never cropped or
# tiled, and the icons sit at fractions of it, measured to the icon's centre.
# Slightly above the middle: Finder draws the name under the icon, and a
# centred tile leaves the pair looking low.
ICON_POSITIONS = {
  "#{APP_NAME}.app" => [0.26, 0.48],
  "Applications" => [0.74, 0.48],
}.freeze
ICON_SIZE = 128
TEXT_SIZE = 12

# Where the window opens on screen. Only its size is load-bearing; the
# origin keeps it clear of the menu bar.
WINDOW_ORIGIN = [200, 120].freeze

abort "usage: ruby dev/dmg_window.rb STAGING WIDTH HEIGHT" unless ARGV.size == 3
staging = ARGV[0]
size = ARGV[1, 2].map { |side| Integer(side, 10) }

DSStore.write(File.join(staging, ".DS_Store"), DSStore::Layout.new(
  volume_name: APP_NAME,
  background: "/.background/background.tiff",
  window: [*WINDOW_ORIGIN, *size],
  icon_size: ICON_SIZE,
  text_size: TEXT_SIZE,
  icons: ICON_POSITIONS.transform_values { |at| at.zip(size).map { |fraction, side| (side * fraction).round } },
))
