# frozen_string_literal: true
require 'json'
require 'open3'
require 'fileutils'
require 'tmpdir'
require 'optparse'

module Demo
  module Assembly
    class Error < StandardError; end
    # The order the chapters are recorded and cut in. The two chapters
    # that restyle the search results follow the search itself, so its
    # query is typed once and the cut between chapters opens on the list
    # it left up.
    ORDER = %w[overview search display-rules columns triage compose markup filing-rules layouts themes].freeze

    def self.command(*args)
      stdout, stderr, status = Open3.capture3(*args)
      raise Error, "#{args.first}: #{stderr.strip}" unless status.success?
      stdout
    rescue Errno::ENOENT
      raise Error, "Missing executable #{args.first}"
    end

    def self.probe(path)
      JSON.parse(command('ffprobe', '-v', 'error', '-show_streams', '-show_format', '-of', 'json', path))
    end

    def self.markers(path)
      File.readlines(path).filter_map do |line|
        match = line.match(/^\s*(\d+)\s+cue\s+(.+?)\s*$/)
        [match[2], match[1].to_i / 1000.0] if match
      end
    end

    def self.seconds(value, timeline)
      return number(value, 'time') if value.is_a?(Numeric)
      spec = value.is_a?(Hash) ? value : { 'cue' => value }
      name = spec.fetch('cue')
      matches = timeline.select { |label, _| label == name }
      occurrence = spec.fetch('occurrence', 1)
      unless occurrence.is_a?(Integer) && occurrence.positive?
        raise Error, 'Cue occurrence must be a positive integer'
      end
      matches.fetch(occurrence - 1) { raise Error, "Missing cue #{name.inspect} occurrence #{occurrence}" }.last +
        number(spec.fetch('offset', 0), 'cue offset')
    end

    def self.number(value, label)
      raise Error, "#{label} must be a finite number" unless value.is_a?(Numeric) && value.finite?
      value.to_f
    end

    # Apply the selected playback speed and add still frames for the remaining time.
    def self.timing(shot, timeline, source_duration:, start:, fps:)
      first = seconds(shot.fetch('in'), timeline)
      last = seconds(shot.fetch('out'), timeline)
      raise Error, 'Selected range is outside the source video' unless first >= 0 && last > first && last <= source_duration
      speed = number(shot.fetch('speed', 1), 'speed')
      raise Error, 'Speed must be positive' unless speed.positive?
      length = (last - first) / speed
      duration = number(shot.fetch('duration', length), 'duration')
      raise Error, 'Duration must be positive' unless duration.positive?
      lead = 0.0
      if (alignment = shot['align'])
        cue = seconds(alignment.fetch('source'), timeline)
        raise Error, 'Aligned cue is outside the selected range' unless cue.between?(first, last)
        lead = number(alignment.fetch('at'), 'alignment time') - start - (cue - first) / speed
        raise Error, 'Cue would be late; trim the source before the cue or choose a later music cue' if lead < -0.5 / fps
        lead = [lead, 0].max
      end
      tail = duration - lead - length
      raise Error, 'Action exceeds its slot; edit the in/out range or increase duration' if tail < -0.5 / fps
      frames = ((start + duration) * fps).round - (start * fps).round
      raise Error, 'Shot is shorter than one output frame' if frames < 1
      { 'in' => first, 'out' => last, 'speed' => speed, 'lead_hold' => lead, 'tail_hold' => [tail, 0].max,
        'frames' => frames, 'start' => start, 'duration' => duration }
    end

    def self.plan(directory, path, music)
      raise Error, "#{path} exists" if File.exist?(path)
      shots = ORDER.map do |id|
        video = File.expand_path("#{id}.mp4", directory)
        timeline = File.expand_path("#{id}.txt", directory)
        raise Error, "Record #{id} first; expected #{video} and #{timeline}" unless File.file?(video) && File.file?(timeline)
        times = markers(timeline)
        { 'video' => video, 'timeline' => timeline, 'in' => 'edit-in', 'out' => 'edit-out',
          'duration' => seconds('edit-out', times) - seconds('edit-in', times) }
      end
      FileUtils.mkdir_p(File.dirname(path))
      File.write(path, JSON.pretty_generate({ 'fps' => 60, 'music' => music && File.expand_path(music),
                                            'music_in' => 0, 'shots' => shots }) + "\n")
      puts "Wrote #{path}; review the ranges, durations and music cues before rendering"
    end

    def self.render(plan_path, output, check_only: false)
      base = File.dirname(File.expand_path(plan_path))
      plan = JSON.parse(File.read(plan_path))
      fps = plan.fetch('fps', 60)
      raise Error, 'fps must be an integer from 1 to 144' unless fps.is_a?(Integer) && fps.between?(1, 144)
      shots = plan.fetch('shots')
      raise Error, 'Plan needs at least one shot' unless shots.is_a?(Array) && !shots.empty?
      current = 0.0
      width = height = nil
      resolved = shots.each_with_index.map do |shot, i|
        video = File.expand_path(shot.fetch('video'), base)
        info = probe(video)
        stream = info.fetch('streams').find { _1['codec_type'] == 'video' }
        raise Error, "No video stream in #{video}" unless stream
        width ||= stream.fetch('width').to_i.div(2) * 2
        height ||= stream.fetch('height').to_i.div(2) * 2
        timeline = shot['timeline'] ? markers(File.expand_path(shot['timeline'], base)) : []
        duration = Float(stream['duration'] || info.fetch('format').fetch('duration'))
        begin
          timing = timing(shot, timeline, source_duration: duration, start: current, fps: fps)
        rescue Error => error
          raise Error, "#{video} (#{duration}s): #{error.message}"
        end
        current += timing.fetch('duration')
        puts format('%d/%d %s: %.3f to %.3f, holds %.3f + %.3f, %d frames',
                    i + 1, shots.length, File.basename(video), timing['in'], timing['out'],
                    timing['lead_hold'], timing['tail_hold'], timing['frames'])
        timing.merge('video' => video)
      end
      total_frames = resolved.sum { _1['frames'] }
      total = total_frames.to_f / fps
      music = plan['music'] && File.expand_path(plan['music'], base)
      raise Error, 'Set music to the soundtrack path in the plan' unless music
      music_info = probe(music)
      raise Error, 'Soundtrack has no audio stream' unless music_info.fetch('streams').any? { _1['codec_type'] == 'audio' }
      music_in = number(plan.fetch('music_in', 0), 'music_in')
      available = Float(music_info.fetch('format').fetch('duration')) - music_in
      raise Error, 'Soundtrack is shorter than the assembled edit; shorten the edit or select more audio' if music_in.negative? || available + 1.0 / fps < total
      puts format('Edit: %.3fs, %dx%d at %d fps', total, width, height, fps)
      return resolved if check_only
      raise Error, "#{output} exists; choose a new output path" if File.exist?(output)
      raise Error, 'Output must end in .mp4' unless File.extname(output).downcase == '.mp4'
      FileUtils.mkdir_p(File.dirname(File.expand_path(output)))
      Dir.mktmpdir('inboxctl-assembly-') do |scratch|
        segments = resolved.each_with_index.map do |shot, i|
          segment = File.join(scratch, format('%03d.mp4', i))
          filter = "trim=start=#{shot['in']}:end=#{shot['out']},setpts=(PTS-STARTPTS)/#{shot['speed']}," \
                   "fps=#{fps},scale=#{width}:#{height}:force_original_aspect_ratio=decrease," \
                   "pad=#{width}:#{height}:(ow-iw)/2:(oh-ih)/2,setsar=1," \
                   "tpad=start_mode=clone:start_duration=#{shot['lead_hold']}:" \
                   "stop_mode=clone:stop_duration=#{shot['tail_hold'] + 1}"
          puts "Encoding shot #{i + 1}/#{resolved.length}"
          command('ffmpeg', '-v', 'error', '-nostdin', '-i', shot['video'], '-an', '-vf', filter,
                  '-frames:v', shot['frames'].to_s, '-c:v', 'libx264', '-preset', 'fast', '-crf', '18',
                  '-pix_fmt', 'yuv420p', segment)
          segment
        end
        list = File.join(scratch, 'segments.txt')
        File.write(list, segments.map { "file '#{_1}'\n" }.join)
        movie = File.join(scratch, 'assembled.mp4')
        command('ffmpeg', '-v', 'error', '-nostdin', '-f', 'concat', '-safe', '0', '-i', list,
                '-ss', music_in.to_s, '-i', music, '-map', '0:v:0', '-map', '1:a:0',
                '-c:v', 'copy', '-c:a', 'aac', '-b:a', '256k', '-t', total.to_s,
                '-movflags', '+faststart', movie)
        final = probe(movie)
        video = final.fetch('streams').find { _1['codec_type'] == 'video' }
        raise Error, 'Encoded frame count differs from the plan' unless video.fetch('nb_frames').to_i == total_frames
        FileUtils.cp(movie, output)
        File.write("#{output}.json", JSON.pretty_generate({ 'plan' => File.expand_path(plan_path),
          'fps' => fps, 'frames' => total_frames, 'duration' => total, 'music' => music,
          'music_in' => music_in, 'shots' => resolved }) + "\n")
      end
      puts "Wrote #{output} and #{output}.json"
    end

    # The phrase lines of Advantage Spots, as measured: eight bars each,
    # about 19.6 seconds at the track's 98 BPM. The last of them to the end
    # of the track is the closing excerpt's.
    PHRASES = [0, 19.176417, 38.781859, 58.397279, 78.027665, 97.658050,
               117.313379, 137.587302, 156.773696, 177.157370].freeze
    CLOSING = 189.264

    # How many slots a phrase is cut into. Four of them is two bars, which
    # is short enough that a chapter's room follows its length closely and
    # long enough that every cut still falls on the music.
    SLOTS_PER_PHRASE = 4

    # The grid a chapter's room is measured in: every phrase line, and the
    # two-bar lines inside it.
    def self.grid
      PHRASES.each_cons(2).flat_map { |from, to|
        (0...SLOTS_PER_PHRASE).map { |step| from + (to - from) * step / SLOTS_PER_PHRASE }
      } + [PHRASES.last]
    end

    # How many slots each take gets: proportional to how long it runs, so
    # the film plays at one speed throughout instead of holding a still
    # frame under one chapter and racing through the next. Every chapter
    # keeps at least one slot, and all of them are handed out.
    def self.slots(lengths, count)
      raise Error, "#{lengths.length} chapters do not fit #{count} slots" if lengths.length > count

      total = lengths.sum
      raise Error, "a take has no length" unless total.positive?

      shares = lengths.map { count * _1 / total }
      given = shares.map(&:floor)
      order = (0...lengths.length).sort_by { |index| -(shares[index] % 1) }
      (count - given.sum).times { |extra| given[order[extra % order.length]] += 1 }
      # A chapter with no slot would not be in the film at all; it takes
      # one from the roomiest.
      given.each_index do |index|
        next if given[index].positive?

        given[given.each_index.max_by { given[_1] }] -= 1
        given[index] += 1
      end
      given
    end

    def self.compilation_plan(directory, music, path)
      raise Error, "#{path} exists" if File.exist?(path)
      takes = ORDER.map do |id|
        video = File.expand_path("#{id}.mp4", directory)
        timeline = File.expand_path("#{id}.txt", directory)
        raise Error, "Complete the #{id} recording first" unless File.file?(video) && File.file?(timeline)
        times = markers(timeline)
        seconds('edit-out', times) # Require a completed take.
        info = probe(video)
        stream = info.fetch('streams').find { _1['codec_type'] == 'video' }
        raise Error, "No video stream in #{video}" unless stream
        last = Float(stream['duration'] || info.fetch('format').fetch('duration'))
        raise Error, "Empty video #{video}" unless last.finite? && last.positive?
        { id: id, video: video, timeline: timeline, length: last }
      end
      lines = grid
      given = slots(takes.map { _1[:length] }, lines.length - 1)
      at = 0
      shots = takes.each_with_index.map do |take, index|
        from = lines[at]
        at += given[index]
        duration = lines[at] - from
        speed = [take[:length] / duration, 1.0].max
        puts format('%s: full take at %.2fx in %.3fs music chapter (%d of %d slots)',
                    take[:id], speed, duration, given[index], lines.length - 1)
        { 'video' => take[:video], 'timeline' => take[:timeline], 'in' => 0.0,
          'out' => take[:length], 'duration' => duration, 'speed' => speed }
      end
      closing = shots.last
      shots << { 'video' => closing['video'], 'in' => [closing['out'] - 2, closing['in']].max,
                 'out' => closing['out'], 'duration' => CLOSING - lines.last }
      FileUtils.mkdir_p(File.dirname(path))
      File.write(path, JSON.pretty_generate({ 'fps' => 60, 'music' => File.expand_path(music),
        'music_in' => 0, 'shots' => shots }) + "\n")
    end
    
    def self.compile(directory, music, output)
      raise Error, 'Provide --music for the compilation' unless music
      raise Error, "#{output} exists" if File.exist?(output)
      plan_path = "#{output}.edit.json"
      FileUtils.mkdir_p(File.dirname(File.expand_path(output)))
      Dir.mktmpdir('compilation-plan-') do |scratch|
        fresh = File.join(scratch, 'edit.json')
        compilation_plan(directory, music, fresh)
        if File.file?(plan_path) && File.read(plan_path) != File.read(fresh)
          backup = "#{plan_path}.#{Time.now.strftime('%Y%m%d-%H%M%S')}-#{Process.pid}.previous"
          FileUtils.cp(plan_path, backup)
          puts "Preserved previous plan in #{backup}"
        end
        FileUtils.cp(fresh, plan_path)
      end
      render(plan_path, output)
    end
    
    def self.run(argv)
      options = {}
      parser = OptionParser.new do |p|
        p.banner = "Usage: ruby dev/assemble_demos.rb --plan RECORDINGS --out edit.json [--music FILE]\n       ruby dev/assemble_demos.rb --render edit.json --out demo.mp4 [--check]"
        p.on('--compile DIRECTORY', 'Fit complete takes to Advantage Spots and add the music') { options[:compile] = File.expand_path(_1) }
        p.on('--plan DIRECTORY') { options[:directory] = File.expand_path(_1) }
        p.on('--render PLAN') { options[:plan] = File.expand_path(_1) }
        p.on('--out FILE') { options[:out] = File.expand_path(_1) }
        p.on('--music FILE') { options[:music] = _1 }
        p.on('--check') { options[:check] = true }
        p.on('-h', '--help') { puts p; return }
      end
      parser.parse!(argv)
      if options[:compile]
        raise Error, 'Use --compile with --music and --out' unless options[:out] && !options[:directory] && !options[:plan] && argv.empty?
        compile(options[:compile], options[:music], options[:out])
        return
      end
      raise Error, 'Choose exactly one of --plan or --render, and provide --out' unless
        options[:out] && [options[:directory], options[:plan]].compact.length == 1 && argv.empty?
      if options[:directory]
        plan(options[:directory], options[:out], options[:music])
      else
        render(options[:plan], options[:out], check_only: options[:check])
      end
    rescue Error, KeyError, TypeError, ArgumentError, JSON::ParserError, Errno::ENOENT => error
      warn "assembly: #{error.message}"
      exit 1
    end
  end
end
