# frozen_string_literal: true

# ruby dev/stamp_version.rb MAJOR.MINOR.PATCH
#
# Writes the version into Cargo.toml and Cargo.lock, in this checkout only,
# so the binary cargo builds reports the version CI assigned. `task version`
# runs this. See dev/release.rb for why the two halves come apart.

require_relative "release"

version = ARGV.fetch(0) { abort "usage: ruby dev/stamp_version.rb MAJOR.MINOR.PATCH" }
manifest = File.read("Cargo.toml")
begin
  Release.check(version, manifest)
  lock = Release.stamp_lock(File.read("Cargo.lock"), "inboxctl", version)
rescue ArgumentError => e
  abort e.message
end
File.write("Cargo.toml", Release.stamp_manifest(manifest, version))
File.write("Cargo.lock", lock)
puts "  Cargo.toml <- version #{version}"
