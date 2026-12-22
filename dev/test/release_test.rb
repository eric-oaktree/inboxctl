# frozen_string_literal: true

# ruby dev/test/release_test.rb

require "minitest/autorun"
require_relative "../release"

class ReleaseTest < Minitest::Test
  MANIFEST = <<~TOML
    [package]
    name = "inboxctl"
    version = "2.7.0"
    edition = "2024"

    [dependencies]
    serde = { version = "1.0.229", features = ["derive"] }
    toml = "1.1.4"
  TOML

  LOCK = <<~TOML
    version = 4

    [[package]]
    name = "inboxctl"
    version = "2.7.0"
    dependencies = [
     "serde",
    ]

    [[package]]
    name = "inboxctl-generator"
    version = "0.1.0"

    [[package]]
    name = "serde"
    version = "1.0.229"
  TOML

  def test_series_comes_from_the_package_table_only
    assert_equal "2.7", Release.series(MANIFEST)
  end

  def test_series_rejects_a_version_that_is_not_three_numbers
    assert_raises(ArgumentError) { Release.series(MANIFEST.sub('"2.7.0"', '"2.7"')) }
    assert_raises(ArgumentError) { Release.series("[dependencies]\nfoo = \"1\"\n") }
  end

  def test_next_version_is_one_past_the_highest_tag_in_the_series
    tags = ["v2.7.0", "v2.7.3", "v2.7.1", "v2.6.9", "v3.0.0", "nightly"]
    assert_equal "2.7.4", Release.next_version("2.7", tags)
  end

  def test_next_version_starts_a_series_at_zero
    assert_equal "2.8.0", Release.next_version("2.8", ["v2.7.3", "v2.79.1", "v12.8.4"])
    assert_equal "2.8.0", Release.next_version("2.8", [])
  end

  def test_next_version_ignores_whitespace_around_tags
    assert_equal "2.7.3", Release.next_version("2.7", ["v2.7.2\n", " v2.7.1 "])
  end

  def test_version_prefers_a_tag_on_the_revision_over_discovery
    tags = ["v2.7.0", "v2.7.3", "v2.7.1"]
    assert_equal "2.7.1", Release.version("2.7", tags, ["v2.7.1\n", "nightly"])
  end

  def test_version_falls_back_to_discovery_without_a_version_tag_on_the_revision
    tags = ["v2.7.0", "v2.7.3"]
    assert_equal "2.7.4", Release.version("2.7", tags, [])
    assert_equal "2.7.4", Release.version("2.7", tags, ["nightly", "v2.7"])
  end

  def test_version_refuses_a_pinned_tag_outside_the_series
    assert_raises(ArgumentError) { Release.version("2.7", [], ["v2.8.0"]) }
    assert_raises(ArgumentError) { Release.version("2.7", [], ["v12.7.0"]) }
  end

  def test_version_refuses_several_different_tags_on_the_revision
    assert_raises(ArgumentError) { Release.version("2.7", [], ["v2.7.1", "v2.7.2"]) }
    assert_equal "2.7.1", Release.version("2.7", [], ["v2.7.1", " v2.7.1"])
  end

  def test_check_accepts_a_version_in_the_series
    assert_equal "2.7.9", Release.check("2.7.9", MANIFEST)
  end

  def test_check_rejects_the_wrong_series_and_malformed_versions
    assert_raises(ArgumentError) { Release.check("2.8.0", MANIFEST) }
    assert_raises(ArgumentError) { Release.check("2.7", MANIFEST) }
    assert_raises(ArgumentError) { Release.check("v2.7.1", MANIFEST) }
    assert_raises(ArgumentError) { Release.check(nil, MANIFEST) }
  end

  ARTIFACTS = { "inboxctl.zip" => "application/zip", "inboxctl.dmg" => "application/x-apple-diskimage" }.freeze

  def test_r2_uploads_write_every_artifact_and_checksum_as_immutable_and_current
    keys = Release.r2_uploads(bucket: "b", version: "1.0.4", artifacts: ARTIFACTS).map { |argv| argv[4] }
    ARTIFACTS.each_key do |name|
      assert_includes keys, "b/releases/v1.0.4/#{name}"
      assert_includes keys, "b/releases/v1.0.4/#{name}.sha256"
      assert_includes keys, "b/#{name}"
      assert_includes keys, "b/#{name}.sha256"
    end
    assert_equal ARTIFACTS.size * 4, keys.size
    assert_equal keys.uniq, keys
  end

  def test_r2_uploads_cache_versioned_objects_longer_than_current_ones
    uploads = Release.r2_uploads(bucket: "b", version: "1.0.4", artifacts: ARTIFACTS)
    ages = uploads.to_h { |argv| [argv[4], argv[argv.index("--cache-control") + 1][/max-age=(\d+)/, 1].to_i] }
    versioned, current = ages.partition { |key, _| key.start_with?("b/releases/") }
    assert versioned.all? { |_, age| age >= 365 * 24 * 3600 }, "versioned objects are cached for at least a year"
    assert current.all? { |_, age| age <= 3600 }, "current objects are cached for at most an hour"
    assert uploads.select { |argv| argv[4].start_with?("b/releases/") }.all? { |argv| argv.include?("--remote") }
  end

  def test_r2_uploads_write_the_versioned_object_before_its_current_alias
    keys = Release.r2_uploads(bucket: "b", version: "1.0.4", artifacts: ARTIFACTS).map { |argv| argv[4] }
    ARTIFACTS.each_key do |name|
      assert_operator keys.index("b/releases/v1.0.4/#{name}"), :<, keys.index("b/#{name}")
    end
  end

  def test_r2_uploads_name_the_file_a_browser_saves_and_type_each_object
    uploads = Release.r2_uploads(bucket: "b", version: "1.0.4", artifacts: ARTIFACTS, dist: "out")
    archive = uploads.find { |argv| argv[4] == "b/inboxctl.zip" }
    assert_equal "out/inboxctl.zip", archive[archive.index("--file") + 1]
    assert_equal "application/zip", archive[archive.index("--content-type") + 1]
    assert_equal "attachment;filename=inboxctl.zip", archive[archive.index("--content-disposition") + 1]
    checksum = uploads.find { |argv| argv[4] == "b/inboxctl.zip.sha256" }
    assert_equal "text/plain", checksum[checksum.index("--content-type") + 1]
    refute_includes checksum, "--content-disposition"
  end

  def test_r2_uploads_reject_a_malformed_version
    assert_raises(ArgumentError) { Release.r2_uploads(bucket: "b", version: "v1.0.4", artifacts: ARTIFACTS) }
  end

  def test_a_workspace_table_before_the_package_leaves_the_version_readable
    workspace = "[workspace]\nmembers = [\"crates/one\"]\n\n[workspace.package]\nversion = \"9.9.9\"\n\n"
    manifest = workspace + MANIFEST
    assert_equal Release.crate_version(MANIFEST), Release.crate_version(manifest)
    assert_equal workspace + Release.stamp_manifest(MANIFEST, "2.7.4"), Release.stamp_manifest(manifest, "2.7.4")
  end

  def test_stamp_manifest_changes_only_the_package_version
    stamped = Release.stamp_manifest(MANIFEST, "2.7.4")
    assert_equal "2.7.4", Release.crate_version(stamped)
    assert_includes stamped, 'serde = { version = "1.0.229"'
    assert_equal MANIFEST.lines.size, stamped.lines.size
  end

  def test_stamp_lock_changes_only_the_named_package
    stamped = Release.stamp_lock(LOCK, "inboxctl", "2.7.4")
    assert_includes stamped, "name = \"inboxctl\"\nversion = \"2.7.4\""
    assert_includes stamped, "name = \"inboxctl-generator\"\nversion = \"0.1.0\""
    assert_includes stamped, "name = \"serde\"\nversion = \"1.0.229\""
  end

  def test_stamp_lock_refuses_an_unknown_package
    assert_raises(ArgumentError) { Release.stamp_lock(LOCK, "nothing", "1.0.0") }
  end
end
