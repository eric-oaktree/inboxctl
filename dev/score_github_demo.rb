#!/usr/bin/env ruby
# frozen_string_literal: true

require "json"
require "open3"
require "fileutils"
require "optparse"
require "digest"
require_relative "demo/score/keypress_timeline"

module GithubDemoScore
  REPO = File.expand_path("..", __dir__)
  ENGINE = File.join(__dir__, "demo/score")
  # Voicings and envelopes follow the user's demo-themes score.
  HARMONIES = [
    ["e3,g3,b3,f#4", "e2", %w[e5 b4 f#5 b4 g5 f#5 e5 b4], 1300],
    ["c3,e3,b3,d4", "c2", %w[g4 b4 d5 e5 d5 b4 g4 e5], 2100],
    ["a3,c4,e4,b4", "a2", %w[e5 b5 a5 e5 b4 c5 e5 a5], 3000],
    ["d3,f#3,a3,b3,e4", "d2", %w[f#5 a5 e5 d5 b4 a4 b4 d5], 2400],
    ["e3,g#3,b3,c#4,f#4", "e2", %w[b5 g#5 f#5 e5 b4 c#5 f#5 e5], 2600],
  ].freeze

  module_function

  # Millisecond proportions at one cycle per second, as in the reference.
  def time_cat(items, duration)
    sorted = items.sort_by(&:first)
    sorted.unshift([0, "silence"]) if sorted.empty? || sorted.first[0] > 0
    groups = sorted.group_by(&:first).map do |ms, entries|
      [ms, entries.length == 1 ? entries.first[1] : "stack(#{entries.map(&:last).join(', ')})"]
    end
    rows = groups.each_with_index.map do |(ms, pattern), i|
      length = (groups.dig(i + 1, 0) || duration) - ms
      raise "Non-positive musical interval" unless length.positive?
      "  [#{length}, #{pattern}], // #{format('%.3f', ms / 1000.0)}s"
    end
    "timeCat(\n#{rows.join("\n")}\n).slow(#{duration / 1000.0})"
  end

  def compose(events, duration_ms)
    saves = events.select { %w[cmd-s super-s meta-s].include?(_1[:key]) }
    raise "Expected four saves for the GitHub rules demo" unless saves.length == 4
    closing = events.find { _1[:key] == "escape" && _1[:ms] > saves.last[:ms] }
    raise "Missing Escape after the final save" unless closing
    sections = [[0, 0, "Opening"]] + saves.each_with_index.map { |e, i| [e[:ms], i + 1, e[:context]] }
    sections << [closing[:ms], 4, "Escape: resolve and decay"]
    harmonic = sections.map do |ms, index, title|
      voicing, root, _, brightness = HARMONIES[index]
      pattern = if ms == closing[:ms]
                  'note(mini("e3,b3,e4,g#4")).s("sine").attack(.008).decay(.85).sustain(0).release(.2).gain(.12)'
                elsif ms.zero?
                  "bass(#{root.to_json})"
                else
                  "scene(#{voicing.to_json}, #{root.to_json}, #{brightness})"
                end
      [ms, pattern]
    end
    melody, accents = [], []
    last_pluck, melodic_index = -1000, 0
    events.each do |event|
      ms, key = event.values_at(:ms, :key)
      index = sections.reverse.find { _1[0] <= ms }[1]
      _, root, notes, brightness = HARMONIES[index]
      if %w[cmd-s super-s meta-s escape].include?(key)
        melodic_index = 0
        next
      end
      if key == "enter" && event[:kind] == "submit"
        accents << [ms, "chord(#{HARMONIES[index][0].to_json}, #{brightness}).gain(.08)"]
      elsif event[:kind] == "typed" || key.length == 1 || key == "space"
        # Every character gets a quiet transient; melody follows fewer keys
        # so fast typing does not become a constant trill.
        accents << [ms, 's("white").hpf(6500).attack(.001).decay(.012).sustain(0).release(.008).gain(.012)']
        next if ms - last_pluck < 180 || key == "space"
        melody << [ms, "pluck(#{notes[melodic_index % notes.length].to_json}, #{brightness})"]
        last_pluck = ms
        melodic_index += 1
      else
        accents << [ms, "pluck(#{notes[melodic_index % notes.length].to_json}, #{brightness}).gain(.095)"]
        melodic_index += 1
      end
    end
    score = <<~JS
      // GitHub rules: #{duration_ms / 1000.0} seconds, keyboard-synchronized.
      // Based on the supplied demo-themes instruments and voicings.
      // Synths only. Times are milliseconds from the original first frame.
      setcpm(60)

      const pluck = (notes, brightness = 1600) =>
        note(mini(notes)).s("triangle").lpf(brightness)
          .attack(.003).decay(.16).sustain(0).release(.08)
          .gain(.16).pan(mini(".35 .65"))
      const chord = (notes, brightness = 1200) =>
        note(mini(notes)).s("triangle").lpf(brightness)
          .attack(.006).decay(.65).sustain(0).release(.18).gain(.105)
      const bass = root =>
        note(mini(root)).struct(mini("x ~ x ~")).s("sine")
          .attack(.004).decay(.20).sustain(0).release(.06).gain(.24)
      const percussion = stack(
        note(mini("c2 ~ ~ ~ c2 ~ ~ ~")).s("sine")
          .attack(.001).decay(.075).sustain(0).release(.03).gain(.24),
        s(mini("~ white ~ white ~ white ~ white")).hpf(6500)
          .attack(.001).decay(.025).sustain(0).release(.015)
          .gain(mini(".025 .045 .025 .035"))
      )
      const scene = (voicing, root, brightness) =>
        stack(chord(voicing, brightness), bass(root), percussion)

      // Each Cmd-S changes harmony on its visible response frame.
      const harmony = #{time_cat(harmonic, duration_ms)}

      // Plucks occur on selected keypresses, without grid quantization.
      const typing = #{time_cat(melody, duration_ms)}

      // Quiet transients for the remaining keys; Enter gets a chord accent.
      const keys = #{time_cat(accents, duration_ms)}

      $: stack(harmony, typing, keys)
    JS
    [score, sections.map { |ms, i, title| { ms: ms, voicing: HARMONIES[i][0], title: title } }, melody.length]
  end

  def main(argv)
    options = { video: File.join(REPO, "demo-github-rules.mp4"), out: File.join(REPO, "dist/github-demo") }
    parser = OptionParser.new do |p|
      p.banner = "Usage: ruby dev/score_github_demo.rb [--video FILE --timeline FILE --out DIR]"
      p.on("--video FILE") { options[:video] = File.expand_path(_1) }
      p.on("--timeline FILE", "Recorded key log or generated keypresses.json") { options[:timeline] = File.expand_path(_1) }
      p.on("--out DIR") { options[:out] = File.expand_path(_1) }
      p.on("--timeline-only", "Extract keys without rendering music") { options[:timeline_only] = true }
      p.on("-h", "--help") { puts p; return }
    end
    parser.parse!(argv)
    raise parser.to_s unless argv.empty?
    output, error, status = Open3.capture3("ffprobe", "-v", "error", "-show_format", "-of", "json", options[:video])
    raise error unless status.success?
    duration = Float(JSON.parse(output).fetch("format").fetch("duration"))
    source_hash = Digest::SHA256.file(options[:video]).hexdigest
    sidecar = options[:video].sub(/\.[^.]+\z/, ".txt")
    timeline = options[:timeline] || (File.file?(sidecar) ? sidecar : nil)
    if timeline && File.extname(timeline) == ".json"
      data = JSON.parse(File.read(timeline), symbolize_names: true)
      raise "Timeline duration differs from the video" if (data.fetch(:duration) - duration).abs > 0.05
      raise "Timeline belongs to another video" if data[:source_sha256] && data[:source_sha256] != source_hash
      events, provenance = data.fetch(:events), data.fetch(:timing)
    elsif timeline
      events = GithubKeypressTimeline.read_log(timeline)
      provenance = "Recorded Demo::Timeline: #{File.basename(timeline)}"
    else
      events = GithubKeypressTimeline.reconstruct(options[:video])
      provenance = "Reconstructed from cursor advances, edited indicators, overlays and script; first visible response at 30 fps, not OS key-down time. Same-frame commands are ordered by the script."
    end
    FileUtils.mkdir_p(options[:out])
    events.sort_by! { _1[:ms] }
    GithubKeypressTimeline.write(events, options[:out], duration, provenance, source_sha256: source_hash)
    puts "Timeline: #{events.length} keys, #{events.count { _1[:kind] == 'submit' }} submits"
    return if options[:timeline_only]
    score, sections, plucks = compose(events, (duration * 1000).round)
    manifest = { video: options[:video], source_sha256: source_hash, timing: provenance,
                 duration: duration, sections: sections, key_count: events.length, pluck_count: plucks }
    manifest_path = File.join(options[:out], "timeline.json")
    score_path = File.join(options[:out], "github-rules.strudel.js")
    File.write(manifest_path, JSON.pretty_generate(manifest) + "\n")
    File.write(score_path, score)
    puts "Scoring #{plucks} melodic keypresses with the reference instruments"
    raise "Rendering failed" unless system("node", File.join(ENGINE, "render.mjs"), manifest_path, score_path)
    puts "Finished: #{File.join(options[:out], 'github-rules-with-music.mp4')}"
  end
end

if $PROGRAM_NAME == __FILE__
  begin
    GithubDemoScore.main(ARGV)
  rescue StandardError => error
    warn error.message
    exit 1
  end
end
