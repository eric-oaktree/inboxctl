# frozen_string_literal: true

# ruby dev/test/ci_secrets_test.rb

require "minitest/autorun"
require "base64"
require "open3"
require "tmpdir"
require_relative "../ci_secrets"

class CiSecretsTest < Minitest::Test
  SECRETS = { "A_TOKEN" => :text, "A_FILE_BASE64" => :file }.freeze

  def test_an_absent_item_is_reported_once
    lines = ci_missing_secrets(nil, secrets: SECRETS, item: "CI Secrets")
    assert_equal 1, lines.size
    assert_includes lines.first, "CI Secrets"
  end

  def test_an_item_carrying_every_field_owes_nothing
    assert_empty ci_missing_secrets(SECRETS.keys, secrets: SECRETS)
  end

  def test_only_the_absent_fields_are_reported
    lines = ci_missing_secrets(["A_TOKEN", "UNRELATED"], secrets: SECRETS)
    assert_equal 1, lines.size
    assert_includes lines.first, "A_FILE_BASE64"
  end

  def test_the_report_names_the_kind_of_field_wanted
    lines = ci_missing_secrets([], secrets: SECRETS)
    assert(lines.any? { |line| line.include?("A_FILE_BASE64") && line.include?("file") })
    assert(lines.any? { |line| line.include?("A_TOKEN") && line.include?("text") })
  end

  def test_every_real_secret_is_referenced_under_one_item
    references = CI_SECRETS.keys.map { |name| ci_reference(name) }
    assert_equal CI_SECRETS.size, references.uniq.size
    assert_equal 1, references.map { |reference| reference.split("/")[0..-2] }.uniq.size
    references.each { |reference| assert_match(%r{\Aop://}, reference) }
  end

  def test_a_reference_ends_in_the_secret_name
    CI_SECRETS.each_key { |name| assert_equal name, ci_reference(name).split("/").last }
  end
  # The two file fields are checked by shape, so the material to check them
  # against is generated here: an actual PKCS#12 and an actual PEM private
  # key, made with openssl.
  def openssl(*arguments)
    _, status = Open3.capture2e("openssl", *arguments)
    skip "openssl is not usable here" unless status.success?
  end

  # A Developer ID export, as far as its bytes go: a certificate and its
  # private key in one password-protected PKCS#12.
  def pkcs12(dir)
    key = File.join(dir, "key.pem")
    certificate = File.join(dir, "cert.pem")
    bundle = File.join(dir, "bundle.p12")
    openssl("req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1",
            "-subj", "/CN=ci-secrets-test", "-keyout", key, "-out", certificate)
    openssl("pkcs12", "-export", "-inkey", key, "-in", certificate,
            "-out", bundle, "-passout", "pass:secret")
    [File.binread(bundle), File.binread(certificate)]
  end

  def notary_key(dir)
    key = File.join(dir, "AuthKey.p8")
    openssl("genpkey", "-algorithm", "EC", "-pkeyopt", "ec_paramgen_curve:P-256", "-out", key)
    File.binread(key)
  end

  def test_a_real_pkcs12_is_taken_as_it_is
    Dir.mktmpdir do |dir|
      bundle, = pkcs12(dir)
      assert_equal bundle, ci_file_bytes("APPLE_CERTIFICATE_P12_BASE64", bundle)
    end
  end

  def test_a_real_pem_private_key_is_taken_as_it_is
    Dir.mktmpdir do |dir|
      key = notary_key(dir)
      assert_equal key, ci_file_bytes("APPLE_NOTARY_KEY_P8_BASE64", key)
    end
  end

  # An attachment someone ran through `base64` first: the encoding is undone
  # once, so what reaches GitHub is encoded exactly once either way.
  def test_a_base64_encoded_pkcs12_is_decoded_once
    Dir.mktmpdir do |dir|
      bundle, = pkcs12(dir)
      assert_equal bundle, ci_file_bytes("APPLE_CERTIFICATE_P12_BASE64", Base64.strict_encode64(bundle))
    end
  end

  def test_the_line_wrapped_output_of_the_base64_utility_is_decoded_too
    Dir.mktmpdir do |dir|
      bundle, = pkcs12(dir)
      wrapped = Base64.encode64(bundle)
      assert_includes wrapped, "\n"
      assert_equal bundle, ci_file_bytes("APPLE_CERTIFICATE_P12_BASE64", wrapped)
    end
  end

  def test_a_base64_encoded_notary_key_is_decoded_once
    Dir.mktmpdir do |dir|
      key = notary_key(dir)
      assert_equal key, ci_file_bytes("APPLE_NOTARY_KEY_P8_BASE64", Base64.strict_encode64(key))
    end
  end

  def test_a_pem_certificate_is_not_accepted_as_the_pkcs12
    Dir.mktmpdir do |dir|
      _, certificate = pkcs12(dir)
      assert_raises(SystemExit) { ci_file_bytes("APPLE_CERTIFICATE_P12_BASE64", certificate) }
    end
  end

  def test_a_pkcs12_is_not_accepted_as_the_notary_key
    Dir.mktmpdir do |dir|
      bundle, = pkcs12(dir)
      assert_raises(SystemExit) { ci_file_bytes("APPLE_NOTARY_KEY_P8_BASE64", bundle) }
    end
  end

  # Decoding is offered only after the raw bytes fail their shape, so a p12
  # that would also read as valid base64 keeps its own bytes.
  def test_a_pkcs12_is_never_read_as_text
    Dir.mktmpdir do |dir|
      bundle, = pkcs12(dir)
      refute_equal ci_base64_decode(bundle), ci_file_bytes("APPLE_CERTIFICATE_P12_BASE64", bundle)
    end
  end

  def test_bytes_that_are_not_base64_decode_to_nothing
    assert_nil ci_base64_decode("\xff\xfe not base64 at all".b)
  end

  def test_an_empty_attachment_is_rejected
    CI_FILE_SHAPES.each_key do |name|
      assert_raises(SystemExit) { ci_file_bytes(name, "".b) }
    end
  end

  def test_a_file_field_without_a_declared_shape_is_left_alone
    bytes = "\xff\x00 anything".b
    assert_equal bytes, ci_file_bytes("SOME_OTHER_FILE", bytes)
  end

  def test_every_file_secret_has_a_shape_to_check
    files = CI_SECRETS.select { |_name, kind| kind == :file }.keys
    assert_equal files.sort, CI_FILE_SHAPES.keys.sort
  end
  # The value reaches `gh` on stdin. It must not appear in the argument
  # list, and `--body` must not be there at all: `gh` reads stdin only when
  # `--body` is absent, and `--body -` sets the secret to a dash.
  def test_the_secret_value_never_reaches_the_argument_list
    command = ci_secret_command("APPLE_CERTIFICATE_P12_BASE64")
    refute_includes command, "--body"
    refute(command.any? { |argument| argument.start_with?("--body") })
  end

  def test_the_command_names_the_secret_the_repository_and_the_environment
    command = ci_secret_command("APPLE_NOTARY_KEY_ID")
    assert_equal %w[gh secret set], command.first(3)
    assert_includes command, "APPLE_NOTARY_KEY_ID"
    assert_includes command, CI_REPOSITORY
    assert_includes command, CI_ENVIRONMENT
  end

  # A dash is what `--body -` used to store, and it survives every check the
  # workflow makes before `base64` turns it into an empty file.
  def test_a_dash_would_pass_the_workflows_emptiness_check
    refute_empty "-"
    assert_empty ci_base64_decode("-").to_s
  end
end
