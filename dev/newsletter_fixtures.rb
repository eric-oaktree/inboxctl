#!/usr/bin/env ruby
# frozen_string_literal: true

# Builds the demo store's newsletter fixtures out of mail that arrived.
#
# A fixture written by hand cannot stand in for a newsletter: the thing
# worth showing in the reader is one somebody's designer built, tables and
# web fonts and all. What cannot go into a demo store is everything a
# newsletter carries besides that design: the pixel that reports it was
# opened, the links that name the subscriber, the address it was sent to.
# So this takes the HTML body
# and nothing else, drops the trackers, fetches every picture once and
# writes it into the file, and rewrites every link to the sender's front
# page. What comes out makes no request when it is drawn and names nobody.
#
#     ruby dev/newsletter_fixtures.rb --list
#     ruby dev/newsletter_fixtures.rb 20309 20338 20334
#
# The files are written to ../inboxctl-generator/scenarios/newsletters, which
# `scenarios/demo.toml` names with `html_file`.

require "base64"
require "fileutils"
require "json"
require "net/http"
require "open3"
require "tmpdir"
require "optparse"
require "uri"

module Newsletters
  STORE = File.expand_path(ENV.fetch("INBOXCTL_DB", "~/.local/share/inboxctl/mail.db"))
  OUT = File.expand_path(ENV.fetch("NEWSLETTER_OUT",
                                   "../inboxctl-generator/scenarios/newsletters"),
                         File.expand_path("..", __dir__))

  # The senders worth showing, and where their links are sent instead of
  # wherever the tracker would have taken them.
  SENDERS = {
    "newsletters@nautil.us" => { slug: "nautilus", home: "https://nautil.us/" },
    "news@terminaltrove.com" => { slug: "terminal-trove", home: "https://terminaltrove.com/" },
    "info@iam8bit.com" => { slug: "iam8bit", home: "https://iam8bit.com/" },
  }.freeze

  # Under this many bytes a picture is a tracker; it is dropped where it
  # stands, without a request.
  TRACKER_BYTES = 200

  # A picture bigger than this is scaled down before it goes in: a hero
  # image at print resolution is most of a megabyte, and the pane it is
  # drawn in is a thousand pixels across.
  PICTURE_LIMIT = 400_000
  PICTURE_WIDTH = 900

  class Error < StandardError; end

  def self.rows(where)
    query = <<~SQL
      SELECT json_object('id', m.id, 'from', m.from_addr, 'name', m.from_name,
                         'subject', m.subject, 'date', m.date)
      FROM messages m WHERE #{where} ORDER BY m.date DESC;
    SQL
    out, err, status = Open3.capture3("sqlite3", "file:#{STORE}?mode=ro", query)
    raise Error, "reading #{STORE}: #{err.strip}" unless status.success?

    out.each_line.map { JSON.parse(_1) }
  end

  def self.raw(id)
    out, err, status = Open3.capture3("sqlite3", "file:#{STORE}?mode=ro",
                                      "SELECT hex(raw) FROM bodies WHERE message_id = #{Integer(id)};")
    raise Error, "reading message #{id}: #{err.strip}" unless status.success?
    hex = out.strip
    raise Error, "message #{id} has no stored body" if hex.empty?

    [hex].pack("H*")
  end

  # The HTML part of a MIME message: the largest one, so a newsletter's
  # design wins over the one-line fallback some of them carry.
  def self.html_part(raw)
    parts(raw).select { _1[:type].start_with?("text/html") }.max_by { _1[:body].bytesize }&.fetch(:body) or
      raise Error, "no text/html part"
  end

  # Every leaf part of a message, decoded. Walks `multipart/*` itself: the
  # store keeps the bytes the server sent, and this only needs the bodies.
  def self.parts(raw)
    head, body = raw.split(/\r?\n\r?\n/, 2)
    return [] if body.nil?

    headers = unfold(head)
    type = headers["content-type"].to_s
    if type.start_with?("multipart/")
      boundary = type[/boundary="?([^";]+)"?/i, 1] or return []
      pieces = body.split(/\r?\n--#{Regexp.escape(boundary)}(?:--)?[ \t]*\r?\n?/)
      return pieces.drop(1).flat_map { parts(_1) }
    end

    [{ type: type.split(";").first.to_s.strip.downcase,
       body: decode(body, headers["content-transfer-encoding"].to_s.strip.downcase,
                    type[/charset="?([^";]+)"?/i, 1]) }]
  end

  def self.unfold(head)
    head.to_s.gsub(/\r?\n[ \t]+/, " ").each_line.filter_map { |line|
      name, value = line.split(":", 2)
      next if value.nil?

      [name.strip.downcase, value.strip]
    }.to_h
  end

  def self.decode(body, encoding, charset)
    bytes = case encoding
            when "base64" then Base64.decode64(body)
            when "quoted-printable" then body.unpack1("M")
            else body
            end
    text = bytes.to_s.dup.force_encoding(charset.nil? || charset.empty? ? "UTF-8" : charset)
    text = text.force_encoding("UTF-8") unless text.valid_encoding?
    text.encode("UTF-8", invalid: :replace, undef: :replace, replace: "")
  end

  # What is left of a newsletter once nothing in it can report on the
  # reader: no script, no remote picture, no link with a token in it, and
  # no address to trace it back to a subscriber.
  def self.safe(html, home)
    text = html.dup
    text.gsub!(%r{<script\b.*?</script>}mi, "")
    text.gsub!(%r{<link\b[^>]*>}i, "")
    text.gsub!(/url\((['"]?)https?:[^)]*\)/i, "none")
    text = pictures(text)
    # Every link goes to the sender's front page: the address bar is what
    # a viewer reads off a hovered link, and the one the tracker carries
    # names the subscriber.
    text.gsub!(/href\s*=\s*(["'])(https?:[^"']*)\1/i) { "href=#{$1}#{home}#{$1}" }
    text.gsub!(/https?:\/\/[^\s"'<>]*(?:unsubscribe|utm_|\?u=|tracking|subscriber)[^\s"'<>]*/i, home)
    scrub_addresses(text)
  end

  # Addresses and the tokens standing in for them. A newsletter writes the
  # subscriber's address into its footer, and its links carry an id that
  # is the same thing by another name.
  def self.scrub_addresses(text)
    text.gsub(/[\w.+-]+@[\w.-]+\.[a-z]{2,}/i) { |address|
      SENDERS.key?(address.downcase) ? address : "reader@example.com"
    }.gsub(/\b[0-9a-f]{16,}\b/i, "").gsub(/\b\d{6,}-[\w-]{6,}\b/, "")
  end

  # Fetches every picture once and writes it into the file as a `data:`
  # URI, so the page draws with no request to anybody. A picture too small
  # to be a design is a tracker and its tag goes; a big one is scaled to
  # the width the pane draws it at before it is written in.
  def self.pictures(html)
    seen = {}
    html.gsub(/<img\b[^>]*>/i) do |tag|
      source = tag[/\bsrc\s*=\s*(["'])(.*?)\1/i, 2] || tag[/\bsrc\s*=\s*([^\s>]+)/i, 1]
      next "" if source.nil? || source.strip.empty?
      next tag if source.start_with?("data:")
      next "" if tag =~ /\b(?:width|height)\s*=\s*["']?[01]["']?/i

      inlined = seen.fetch(source) { seen[source] = fetch(source) }
      next "" if inlined.nil?

      tag.sub(/\bsrc\s*=\s*(["']).*?\1/i, %(src="#{inlined}"))
        .sub(/\bsrc\s*=\s*([^\s>"']+)/i, %(src="#{inlined}"))
    end
  end

  def self.fetch(source)
    uri = URI.parse(source.strip.gsub(/&amp;/, "&"))
    return nil unless uri.is_a?(URI::HTTP)

    response = Net::HTTP.get_response(uri) { _1 }
    3.times do
      break unless response.is_a?(Net::HTTPRedirection)

      uri = URI.join(uri, response["location"])
      response = Net::HTTP.get_response(uri)
    end
    return warn("  ? #{response.code} for #{uri}") unless response.is_a?(Net::HTTPSuccess)

    body = response.body.to_s
    type = response["content-type"].to_s.split(";").first.to_s.strip
    return warn("  ? #{type.inspect} is not a picture: #{uri}") unless type.start_with?("image/")
    return nil if body.bytesize <= TRACKER_BYTES

    if body.bytesize > PICTURE_LIMIT
      smaller = scaled(body)
      return warn("  ? #{body.bytesize} bytes and would not scale: #{uri}") if smaller.nil?

      puts format("  scaled %.0f KB to %.0f KB", body.bytesize / 1024.0, smaller.bytesize / 1024.0)
      body = smaller
      type = "image/jpeg"
    end
    "data:#{type};base64,#{Base64.strict_encode64(body)}"
  rescue StandardError => error
    warn "  ? #{source}: #{error.class}: #{error.message}"
    nil
  end

  # The same picture at the width the reader draws it, as a JPEG. A
  # newsletter's hero image is sized for print and the pane is not.
  def self.scaled(body)
    Dir.mktmpdir("newsletter-picture-") do |dir|
      source = File.join(dir, "source")
      target = File.join(dir, "scaled.jpg")
      File.binwrite(source, body)
      _, error, status = Open3.capture3("ffmpeg", "-v", "error", "-i", source,
                                        "-vf", "scale='min(#{PICTURE_WIDTH},iw)':-1",
                                        "-q:v", "6", target)
      next warn("  ? ffmpeg: #{error.strip}") unless status.success? && File.size?(target)

      File.binread(target)
    end
  end

  def self.build(id)
    row = rows("m.id = #{Integer(id)}").first or raise Error, "no message #{id}"
    sender = SENDERS.fetch(row["from"].to_s.downcase) do
      raise Error, "#{row["from"]} is not one of the senders this builds from"
    end
    puts "#{row["id"]} #{row["name"]}: #{row["subject"]}"
    body = safe(html_part(raw(row["id"])), sender[:home])
    FileUtils.mkdir_p(OUT)
    path = File.join(OUT, "#{sender[:slug]}.html")
    File.write(path, body)
    puts format("  wrote %s (%.1f KB)", path, File.size(path) / 1024.0)
    row.merge("path" => path)
  end

  def self.run(argv)
    options = {}
    OptionParser.new do |p|
      p.banner = "Usage: ruby dev/newsletter_fixtures.rb [--list] [ID...]"
      p.on("--list", "List the newsletters this can build from") { options[:list] = true }
      p.on("-h", "--help") { puts p; return }
    end.parse!(argv)

    addresses = SENDERS.keys.map { "'#{_1}'" }.join(", ")
    if options[:list] || argv.empty?
      rows("m.from_addr IN (#{addresses})").first(30).each do |row|
        puts format("%-7d %-16s %s", row["id"], row["name"].to_s[0, 16], row["subject"])
      end
      return
    end

    argv.each { build(_1) }
  rescue Error => error
    warn "newsletter fixtures: #{error.message}"
    exit 1
  end
end

Newsletters.run(ARGV) if $PROGRAM_NAME == __FILE__
