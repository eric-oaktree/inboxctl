# frozen_string_literal: true

# The release version, and how it reaches the build.
#
# A version is MAJOR.MINOR.PATCH and its halves come from two places on
# purpose. MAJOR.MINOR is a decision, so it lives in Cargo.toml where a person
# edits it. PATCH counts releases of that series, so nobody maintains it by
# hand: CI takes the highest `vMAJOR.MINOR.N` tag and adds one, and the tag
# it then pushes is the record of which revision shipped as which version.
# A person who tags the revision `vMAJOR.MINOR.PATCH` before releasing it
# chooses PATCH instead, and that tag wins over the count.
#
# Cargo reads the version from Cargo.toml and nowhere else, `VERSION` in
# src/version.rs is `env!("CARGO_PKG_VERSION")`, so the resolved number is
# written into Cargo.toml and Cargo.lock before the build, in the checkout
# only; nothing commits it. Cargo.lock has to follow because `--locked`
# refuses a manifest whose version the lock file does not carry.
#
# Required by dev/stamp_version.rb and by the release workflow; kept out of both so
# the arithmetic can be tested without either.
module Release
  # A release version, capturing MAJOR.MINOR and PATCH separately: the two
  # halves are compared against different things.
  VERSION = /\A(\d+\.\d+)\.(\d+)\z/

  # A version tag, as `git tag --list` or a jj tag prints it.
  TAG = /\Av(\d+\.\d+)\.(\d+)\z/

  module_function

  # The `version = "..."` line of the `[package]` table, as a regexp with the
  # value captured. Anchored to the first `[package]` because dependency
  # tables carry `version` keys of their own further down.
  def package_version_pattern
    /(\A[^\[]*\[package\][^\[]*?^version = ")([^"]+)(")/m
  end

  # The version Cargo.toml names.
  def crate_version(cargo_toml)
    cargo_toml[package_version_pattern, 2] or raise ArgumentError, "no [package] version in Cargo.toml"
  end

  # The MAJOR.MINOR half of the crate version: the part a person decides.
  def series(cargo_toml)
    version = crate_version(cargo_toml)
    match = version.match(VERSION) or
      raise ArgumentError, "Cargo.toml version #{version.inspect} is not MAJOR.MINOR.PATCH"
    match[1]
  end

  # The next version in `series`, given every tag the repository has: one
  # past the highest `v<series>.N`, or `.0` when the series has no tag yet.
  # Tags from other series are not consulted, so a new MAJOR.MINOR starts at
  # .0 and an old one keeps counting where it left off.
  def next_version(series, tags)
    patches = tags.map { |tag| tag.strip.match(TAG) }
      .compact
      .select { |match| match[1] == series }
      .map { |match| match[2].to_i }
    "#{series}.#{patches.empty? ? 0 : patches.max + 1}"
  end

  # The version to release: the one a `vX.Y.Z` tag on the released revision
  # names, when a person put one there, otherwise `next_version`. A pinned
  # tag must still be in `series`, since the build refuses any other, and
  # several different ones on one revision are refused rather than guessed.
  def version(series, tags, head_tags)
    pinned = head_tags.filter_map { |tag| tag.strip.match(TAG) }.map { |match| match[0].delete_prefix("v") }.uniq
    return next_version(series, tags) if pinned.empty?

    raise ArgumentError, "revision carries several version tags: #{pinned.map { "v#{_1}" }.join(", ")}" if pinned.size > 1

    version = pinned.first
    version.start_with?("#{series}.") or
      raise ArgumentError, "tag v#{version} is not in the #{series} series named by Cargo.toml"
    version
  end

  # Checks that `version` is a release version in the series Cargo.toml
  # names; returns it.
  def check(version, cargo_toml)
    match = version.to_s.match(VERSION) or
      raise ArgumentError, "RELEASE_VERSION=#{version.inspect} is not MAJOR.MINOR.PATCH"
    expected = series(cargo_toml)
    if match[1] != expected
      raise ArgumentError, "RELEASE_VERSION=#{version.inspect} is not in the #{expected} series named by Cargo.toml"
    end
    version
  end

  # Cargo.toml with its package version replaced.
  def stamp_manifest(cargo_toml, version)
    cargo_toml.sub(package_version_pattern) { "#{Regexp.last_match(1)}#{version}#{Regexp.last_match(3)}" }
  end

  # Where a release goes on R2, as wrangler invocations.
  #
  # Every artifact is written twice. `releases/v<version>/<name>` is
  # immutable: nothing is ever written over it, so it is cached for a year
  # and the version's URL stays good for as long as the bucket exists.
  # `<name>` at the bucket root is the current release, the object the
  # website links to; it is rewritten by every release and cached briefly,
  # so a download started minutes after a release gets the new one.
  #
  # `artifacts` maps a file in `dist/` to its media type. Each returns as an
  # argv array, wrangler's own name first, ready for `system(*argv)`.
  R2_IMMUTABLE = "public,max-age=31536000,immutable"
  R2_CURRENT = "public,max-age=300"

  def r2_uploads(bucket:, version:, artifacts:, dist: "dist")
    version.to_s.match?(VERSION) or raise ArgumentError, "#{version.inspect} is not MAJOR.MINOR.PATCH"
    artifacts.flat_map do |name, content_type|
      [["releases/v#{version}/#{name}", R2_IMMUTABLE], [name, R2_CURRENT]].flat_map do |key, cache|
        [
          r2_put(bucket, key, "#{dist}/#{name}", content_type, cache, disposition: "attachment;filename=#{name}"),
          r2_put(bucket, "#{key}.sha256", "#{dist}/#{name}.sha256", "text/plain", cache),
        ]
      end
    end
  end

  def r2_put(bucket, key, file, content_type, cache_control, disposition: nil)
    argv = ["wrangler", "r2", "object", "put", "#{bucket}/#{key}", "--file", file,
            "--content-type", content_type, "--cache-control", cache_control]
    argv += ["--content-disposition", disposition] if disposition
    argv + ["--remote", "--force"]
  end

  # Cargo.lock with the version of package `name` replaced. The lock file
  # lists every package as `[[package]]` followed by `name` and `version`
  # lines, in that order.
  def stamp_lock(cargo_lock, name, version)
    pattern = /(\[\[package\]\]\nname = "#{Regexp.escape(name)}"\nversion = ")([^"]+)(")/
    cargo_lock.match?(pattern) or raise ArgumentError, "no package #{name.inspect} in Cargo.lock"
    cargo_lock.sub(pattern) { "#{Regexp.last_match(1)}#{version}#{Regexp.last_match(3)}" }
  end
end
