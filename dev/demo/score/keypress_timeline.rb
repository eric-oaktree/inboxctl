# frozen_string_literal: true

require "json"
require "open3"
require "digest"

module GithubKeypressTimeline
  # Coordinates and control frames were reviewed against this recording.
  # Times identify the first visible response, not an OS input timestamp.
  SOURCE_SHA = "44bb930cb988ac0bcb1c73eedf256f2b89dd40a25e2ee71ba3a55eefcf88a528"
  CONTROLS = [
    [1, "/", "Search", "key"],
    [69, "enter", "Submit search", "submit"],
    [118, "c", "Open filing rules", "key"],
    [118, "r", "Open filing rules", "key"],
    [140, "alt->", "End of filing rules", "key"],
    [140, "enter", "New filing-rule line", "key"],
    [512, "escape", "Close filing rules", "key"],
    [538, "g", "Open folder chooser", "key"],
    [578, "enter", "Open GitHub folder", "submit"],
    [621, "ctrl-l", "Expand GitHub", "key"],
    [636, "ctrl-j", "Select organization", "key"],
    [663, "ctrl-l", "Expand organization", "key"],
    [678, "ctrl-j", "Select repository", "key"],
    [727, "c", "Open display rules", "key"],
    [727, "d", "Open display rules", "key"],
    [749, "alt->", "End of display rules", "key"],
    [963, "alt->", "End of display rules", "key"],
    [963, "enter", "New success-rule line", "key"],
    [1123, "alt->", "End of display rules", "key"],
    [1123, "enter", "New failure-rule line", "key"],
    [1292, "escape", "Close display rules", "key"],
    [1317, "j", "Read next message", "key"],
    [1339, "j", "Read next message", "key"],
    [1360, "alt-j", "Scroll message", "key"],
    [1368, "alt-j", "Scroll message", "key"],
    [1390, "j", "Read next message", "key"],
    [1414, "k", "Read previous message", "key"],
    [1417, "k", "Read previous message", "key"],
  ].freeze

  module_function

  def raw_frames(video, filter, bytes)
    Open3.popen3("ffmpeg", "-v", "error", "-i", video, "-filter_complex", filter,
                 "-f", "rawvideo", "-pix_fmt", "gray", "-") do |input, output, errors, process|
      input.close
      error_reader = Thread.new { errors.read }
      index = 0
      while (frame = output.read(bytes))
        raise "Truncated raw frame" unless frame.bytesize == bytes
        yield index, frame
        index += 1
      end
      message = error_reader.value
      raise "ffmpeg: #{message}" unless process.value.success?
    end
  end

def script_texts
  source = File.expand_path("../../demo_github_rules.rb", __dir__)
  code = 'ENV["DRY_RUN"]="1"; require ARGV.fetch(0); puts JSON.generate([QUERY, FILE_RULE, ROOT, *DISPLAY_RULES])'
  output, error, status = Open3.capture3("ruby", "-rjson", "-e", code, source)
  raise error unless status.success?
  JSON.parse(output.lines.last)
end

  def event(frame, key, context, kind, evidence)
    { ms: (frame * 1000.0 / 30).round, frame: frame, key: key, context: context, kind: kind, evidence: evidence }
  end

  def reconstruct(video)
    raise "Visual key extraction only supports the reviewed September 4 take; supply a recorded --timeline" unless Digest::SHA256.file(video).hexdigest == SOURCE_SHA
    puts "Extracting cursor movements from 1,474 video frames"
    cursors = []
    raw_frames(video, "crop=2160:1200:720:0,scale=1080:600,format=gray,erosion", 1080 * 600) do |index, frame|
      hits = Hash.new { |h, k| h[k] = [] }
      (0...600).each do |y|
        frame.byteslice(y * 1080, 1080).to_enum(:scan, /[\xC0-\xFF]{4,}/n).each do
          match = Regexp.last_match
          hits[match.begin(0)] << y
        end
      end
      cursor = hits.select { |_, ys| ys.length >= 10 }.max_by { |_, ys| ys.length }
      cursors << { frame: index, x: cursor && cursor[0] * 2 + 720, y: cursor && cursor[1].first * 2 }
      puts "  inspected #{index + 1} frames" if (index + 1) % 300 == 0
    end
    # Each range contains one known string and its cursor's initial position.
    # The failure-rule newline and first character share a recorded frame.
    ranges = [[1, 68, 12, true], [140, 496, 1036, true], [538, 577, 406, true],
              [727, 928, 990, true], [963, 1088, 1036, true], [1123, 1242, 1084, false]]
    contexts = ["Search query", "Filing rule", "Folder name", "Color rule", "Success rule", "Failure rule"]
    events = CONTROLS.map { |frame, key, context, kind| event(frame, key, context, kind, "Reviewed frame and script; keys in the same command may share a frame") }
    ranges.zip(script_texts, contexts).each do |(first, last, y, skip_empty), text, context|
      moves = cursors[first..last].select { _1[:y] == y }.chunk { _1[:x] }.map { |_, group| group.first }
      moves.shift if skip_empty
      raise "#{context}: found #{moves.length} cursor changes for #{text.length} characters" unless moves.length == text.length
      moves.zip(text.chars).each do |position, character|
        events << event(position[:frame], character == " " ? "space" : character, context, "typed", "Cursor advance matched to script character")
      end
      puts "  #{context}: #{text.length} characters matched"
    end
    puts "Detecting Cmd-S from the edited indicator disappearing"
    states = [false, false]
    saves = []
    filter = "[0:v]split[a][b];[a]crop=116:26:1880:736[a1];[b]crop=116:26:2130:736[b1];[a1][b1]hstack,format=gray"
    raw_frames(video, filter, 232 * 26) do |index, frame|
      counts = [0, 0]
      26.times { |y| 232.times { |x| counts[x / 116] += 1 if frame.getbyte(y * 232 + x) > 110 } }
      current = counts.map { _1 > 350 }
      which = index < 600 ? 0 : 1
      saves << index if states[which] && !current[which]
      states = current
    end
    raise "Expected four rule saves; found #{saves.length}" unless saves.length == 4
    saves.zip(["Save filing rule", "Save color rule", "Save success rule", "Save failure rule"]).each do |frame, context|
      events << event(frame, "cmd-s", context, "submit", "Edited indicator disappeared")
    end
    events.sort_by { _1[:ms] }
  end

  def read_log(path)
    context = "Recorded keypress"
    events = []
    File.readlines(path).each do |line|
      if (scene = line.match(/^\s*\d+\s+scene\s+(.+)$/))
        context = scene[1].strip
        next
      end
      if (submit = line.match(/^\s*(\d+)\s+submit\s+([^:]+):\s*(.*)$/))
        previous = events.reverse.find { _1[:ms] == submit[1].to_i && _1[:key] == submit[2] }
        raise "Submit without a matching key" unless previous
        previous[:kind], previous[:context] = "submit", submit[3]
        next
      end
      match = line.match(/^\s*(\d+)\s+key\s+(.+?)\s*$/)
      next unless match
      key = match[2]
      submit = %w[cmd-s super-s meta-s].include?(key) ||
               (key == "enter" && ["Search for the mail GitHub sent", "Open the folder the rule made"].include?(context))
      events << { ms: match[1].to_i, key: key, kind: submit ? "submit" : "key",
                  context: context, evidence: "Timeline key timestamp; see source header for provenance" }
    end
    raise "No keypresses in #{path}" if events.empty?
    events.sort_by { _1[:ms] }
  end

  def write(events, out, duration, provenance, source_sha256:)
    raise "Keypress outside the video" unless events.all? { _1[:ms].between?(0, (duration * 1000).floor) }
    payload = { timing: provenance, duration: duration, source_sha256: source_sha256, events: events }
    File.write(File.join(out, "keypresses.json"), JSON.pretty_generate(payload) + "\n")
    lines = ["# #{provenance}", "# milliseconds from frame zero; key and submit at the same time describe one press"]
    events.each do |e|
      lines << format("%7d  key     %s", e[:ms], e[:key])
      lines << format("%7d  submit  %s: %s", e[:ms], e[:key], e[:context]) if e[:kind] == "submit"
    end
    File.write(File.join(out, "keypresses.txt"), lines.join("\n") + "\n")
  end
end
