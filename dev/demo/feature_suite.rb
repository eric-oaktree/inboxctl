# frozen_string_literal: true

require 'optparse'
require_relative 'utils'
require_relative 'assembly'
require_relative '../demo_display_rules'

module Demo
  module Features
    Feature = Struct.new(:id, :title, :setup, :scenes, keyword_init: true)
    REGISTRY = {}
    BASE_LAYOUT = '( folders / tags ) | ( message_list / message )'
    # The soundtrack the chapters are cut to, unless one is named. Its
    # length is what Assembly::CHAPTERS divides into the chapter slots.
    MUSIC = File.join(Demo::REPO, 'assets', 'KetsaAdvantageSpots.mp3')
    GITHUB = 'from:notifications@not-github.com'
    # The newsletters the inbox opens on. Their pictures are in the
    # message itself, and `block_images` holds even those back until a
    # rule says the sender is safe, so the copy this records against
    # carries the rule from the start: the film opens on the design
    # instead of on the load-images button.
    NEWSLETTERS = %w[nautil.us terminaltrove.com iam8bit.com].freeze
    SAFE_RULE = "#{NEWSLETTERS.map { |host| "from:#{host}" }.join(' or ')} -> safe\n"

    def self.define(id, title, setup: :inbox, &block)
      REGISTRY[id] = Feature.new(id: id, title: title, setup: setup, scenes: block)
    end

    class Session < Demo::Session
      attr_accessor :feature

      def sender_address
        text = File.read(snapshot.config_file('inboxctl', 'config.toml'))
        addresses = text.split(/^\s*\[\[accounts\]\]\s*(?:#.*)?$/).drop(1).filter_map do |account|
          fields = account.split(/^\s*\[/, 2).first
          next if fields.match?(/^\s*enabled\s*=\s*false\b/)
          value = fields[/^\s*email_address\s*=\s*("[^"\n]*"|'[^'\n]*')/, 1]
          next unless value
          value.start_with?("'") ? value[1...-1] : JSON.parse(value)
        end
        requested = ENV['DEMO_FROM']
        address = requested || addresses.first
        unless address && addresses.include?(address) && address.match?(/\A[^\s@]+@[^\s@]+\z/)
          raise Refused, 'Set email_address on an enabled demo account; DEMO_FROM may select one of those addresses'
        end
        address
      end
      
def reopen_draft(id)
  press('shift-k')
  wait_until("saved draft #{id} selected") { _1.dig('selected', 'id') == id }
  cue('draft-selected')
  wait(1)
  # The reader loads the selected body asynchronously. Edit Draft is a
  # no-op until that body is a draft, so retry until the composer opens.
  wait_until('draft reopening') do |state|
    next true if state.dig('open', 'composing')
    raise Refused, 'Selection changed before reopening the saved draft' unless state.dig('selected', 'id') == id
    press('n', '250ms', 'e')
    status.dig('open', 'composing')
  end
end

      # Puts the address suggestions away, if they are up.
      #
      # The book offers while a recipient is being typed, and Tab takes
      # the offer instead of walking the form: a take that typed an
      # address the cast happens to match would file the subject as a
      # second recipient. Escape puts the list away, and with no list up
      # it is the composer's own close, which asks what to do with the
      # message. So the window is asked first.
      def dismiss_suggestions
        return unless status.dig('open', 'completing')
        press('escape', overlay: false)
        wait_until('the address suggestions closing') { !_1.dig('open', 'completing') }
      end

      def typist
        @typist ||= Typing::Typist.new(seed: feature.id, wpm: 180, variation: 0.12,
                                      error_rate: 0, hesitation_rate: 0, overlay: false)
      end

      def type_text(text)
        before = typist.commands.length
        typist.type(text)
        typist.commands.drop(before).each { control(*_1) }
      end

      def cue(name, timed_by: :now)
        mark('cue', name, timed_by: timed_by)
      end

      def shot(name)
        Scene.live(name) { |session| yield session }
      end

      def query(text, minimum: 1)
        current = status
        previous = current.dig('view', 'title') == @last_query ? @last_query : nil
        return if previous == text && current.dig('view', 'rows').to_i >= minimum
        press('/')
        press('ctrl-e', overlay: false)
        if previous
          previous += ' ' unless previous.empty? || previous.match?(/\s\z/)
          common = previous.chars.zip(text.chars).take_while { |a, b| a == b }.length
          removed = previous.length - common
          press(*Array.new(removed, 'backspace'), overlay: false) if removed.positive?
          type_text(text[common..]) unless text[common..].empty?
        else
          press('ctrl-u', overlay: false)
          type_text(text)
        end
        wait(0.5)
        press('enter')
        cue('search-submit', timed_by: :last_key)
        wait_until("results for #{text}", timeout: 30) do |state|
          !state.dig('open', 'searching') && state.dig('view', 'title') == text &&
            state.dig('view', 'rows').to_i >= minimum
        end
        @last_query = text
        cue('search-results')
      end

      def folder(path, minimum: 1)
        wait_until("folder #{path}", timeout: 30) do |state|
          if !state.dig('open', 'picker') && state.dig('view', 'title').to_s.include?(path) &&
             state.dig('view', 'rows').to_i >= minimum
            next true
          end
          # The picker copies the sidebar entries when opened. A rules pass
          # can create database folders before the sidebar receives them.
          press('escape') if state.dig('open', 'picker')
          press('g')
          type_text(path)
          wait(0.3)
          press('enter')
          false
        end
      end

      def unthread
        press('o', 't') if status.dig('view', 'threaded')
      end

      # Walks the selection down to the next message from `sender`, which
      # is how a take opens a message it can name without searching for
      # it. The rows near the top of a view are what a chapter opens on,
      # so a sender further down than `limit` is a store that changed
      # under the take.
      def select_from(sender, limit: 12)
        limit.times do
          return if status.dig('selected', 'from').to_s.downcase.include?(sender)

          select_next
        end
        raise Refused, "no message from #{sender} in the first #{limit} rows"
      end

      def select_next
        previous = status.dig('selected', 'id')
        press('j')
        wait_until('another selected message') do |state|
          id = state.dig('selected', 'id')
          id && id != previous
        end
      end

      def edit(name)
        Editing.open(self, name, typist: typist)
      end

      def sql(statement)
        output, error, result = Open3.capture3('sqlite3', '-readonly', '-json', snapshot.db, statement)
        raise Refused, "reading demo store: #{error.strip}" unless result.success?
        output.strip.empty? ? [] : JSON.parse(output)
      end

      def prepare
        return if feature.setup == :current
        case feature.setup
        when :inbox then folder('INBOX', minimum: 6)
        when :github then query(GITHUB, minimum: 8)
        end
        unthread
        press('shift-k', overlay: false)
        control('move', '0', '0')
        wait(1)
      end

      def verify_draft(subject, recipient:, includes:)
        escaped = subject.gsub("'", "''")
        rows = sql(<<~SQL)
          SELECT m.id, m.to_addrs, m.flags, m.imap_uid, t.body_text
          FROM messages m JOIN message_text t ON t.message_id = m.id
          WHERE m.subject = '#{escaped}';
        SQL
        valid = rows.length == 1 && (rows[0]['flags'].to_i & 8) != 0 &&
                rows[0]['imap_uid'].nil? && rows[0]['to_addrs'].include?(recipient) &&
                includes.all? { rows[0]['body_text'].include?(_1) }
        raise Refused, 'The saved draft does not match the composed message' unless valid
        cue('draft-verified')
        rows.first
      end

      # A saved reply, found by the subject it inherited from the message
      # it answers. Only a local draft counts: a draft carries flag 8 and
      # has no server uid, so the original in the same thread is passed
      # over even though its subject shares the prefix.
      def verify_reply(prefix, includes:)
        escaped = prefix.gsub("'", "''")
        rows = sql(<<~SQL)
          SELECT m.id, m.flags, m.imap_uid, t.body_text
          FROM messages m JOIN message_text t ON t.message_id = m.id
          WHERE m.subject LIKE '#{escaped}%';
        SQL
        drafts = rows.select { (_1.fetch('flags').to_i & 8) != 0 && _1.fetch('imap_uid').nil? }
        raise Refused, "Expected one saved reply to #{prefix}, found #{drafts.length}" unless drafts.length == 1
        body = drafts.first.fetch('body_text').to_s
        missing = includes.reject { body.include?(_1) }
        raise Refused, "The saved reply lost #{missing.join(', ')}" unless missing.empty?
        cue('reply-verified')
        drafts.first
      end

      private

      def stage
        super
        path = snapshot.config_file('inboxctl', 'config.toml')
        text = File.read(path)
        address = sender_address
        # Replace identities only in this disposable configuration copy.
        text.gsub!(/^[ \t]*\[\[?accounts\.identities[^\n]*\n.*?(?=^[ \t]*\[|\z)/m, '')
        accounts = text.split(/(?=^[ \t]*\[\[accounts\]\][ \t]*$)/)
        account = accounts.drop(1).find { _1.match?(/^[ \t]*email_address\s*=\s*["']#{Regexp.escape(address)}["']/) }
        raise Refused, 'Demo sender account was not found' unless account
        account << "\n[[accounts.identities]]\nname = \"Demo sender\"\nfrom = #{address.to_json}\n"
        text = accounts.join
        { 'general' => { 'editor' => '"emacs-internal"' },
          'ui' => { 'layout' => BASE_LAYOUT.inspect, 'compose_mail' => '"pane"',
                    'clock_format' => '""' } }.each do |table, values|
          values.each { |key, value| text = DisplayClip.setting(text, table, key, value) }
        end
        File.write(path, text)
        File.write(snapshot.config_file('inboxctl', 'rules'), '')
        File.write(snapshot.config_file('inboxctl', 'display-rules'), SAFE_RULE)
      end
    end

    SESSION_VERSION = 1

    def self.record_sequence(features, directory, dry_run: false, resume: false)
      previous_out = ENV['OUT']
      if dry_run || ENV.key?('DRY_RUN')
        features.each { record(_1, directory, dry_run: true) }
        return
      end
      raise Refused, 'KEEP, KEEP_WINDOW, DEMO_RUN and DEMO_SOCK are not supported by the feature suite' if
        %w[KEEP KEEP_WINDOW DEMO_RUN DEMO_SOCK].any? { ENV.key?(_1) }
      FileUtils.mkdir_p(directory)
      manifest_path = File.join(directory, 'session.json')
      expected = { 'version' => SESSION_VERSION, 'features' => features.map(&:id) }
      existing = features.any? { File.exist?(File.join(directory, "#{_1.id}.mp4")) }
      if existing
        raise Refused, 'Record into a new --out directory, or use --resume for this continuous session' unless resume
        unless File.file?(manifest_path) && JSON.parse(File.read(manifest_path)) == expected
          raise Refused, 'These recordings belong to a different session; choose a new --out directory'
        end
      end
      File.write(manifest_path, JSON.pretty_generate(expected) + "\n")
      prefix = resume ? features.take_while { completed?(directory, _1.id) }.length : 0
      return if prefix == features.length
      features.drop(prefix).each do |feature|
        archive_incomplete(directory, feature.id) if resume
      end
      ENV['OUT'] = File.join(directory, "#{features.first.id}.mp4")
      settings = Settings.new(name: "feature-suite-#{Process.pid}")
      session = Session.new(settings)
      session.feature = features.first
      begin
        session.start
        return if settings.stage_only
        session.prepare
        features.each_with_index do |feature, index|
          session.feature = feature
          scenes = feature.scenes.call(session)
          if index < prefix
            puts "Replaying #{index + 1}/#{features.length}: #{feature.title} to restore session state"
            session.prepare unless index.zero?
            session.play(scenes)
            next
          end
          puts "Recording #{index + 1}/#{features.length}: #{feature.title}"
          settings.record_to(File.join(directory, "#{feature.id}.mp4"))
          session.start_recording
          session.cue('edit-in')
          session.prepare unless index.zero?
          session.play(scenes)
          session.cue('edit-out')
          session.wait(1.5)
          session.screenshot
          session.stop_recording
        end
      ensure
        session.finish
      end
    ensure
      ENV['OUT'] = previous_out if defined?(previous_out)
    end

    def self.record(feature, directory, dry_run: false, resume: false)
      previous_out = ENV['OUT']
      if resume && completed?(directory, feature.id)
        puts "Keeping completed #{feature.id} recording"
        return
      end
      raise Refused, 'KEEP, KEEP_WINDOW, DEMO_RUN and DEMO_SOCK are not supported by the feature suite' if
        %w[KEEP KEEP_WINDOW DEMO_RUN DEMO_SOCK].any? { ENV.key?(_1) }
      ENV['OUT'] = File.join(directory, "#{feature.id}.mp4")
      settings = Settings.new(name: "feature-#{feature.id}-#{Process.pid}")
      session = Session.new(settings)
      session.feature = feature
      scenes = feature.scenes.call(session)
      if dry_run || settings.dry_run
        puts "#{feature.id}: #{feature.title} -> #{settings.out}"
        puts "  setup before recording: #{feature.setup}"
        scenes.each_with_index { |scene, i| puts "  #{i + 1}. #{scene.title}" }
        return
      end
      FileUtils.mkdir_p(directory)
      archive_incomplete(directory, feature.id) if resume
      raise Refused, "#{settings.out} exists; choose a new --out directory" if File.exist?(settings.out)
      begin
        session.start
        return if settings.stage_only
        session.prepare
        session.start_recording
        session.wait(2)
        session.cue('edit-in')
        session.play(scenes)
        session.cue('edit-out')
        session.wait(3)
        session.screenshot
        session.stop_recording
      ensure
        session.finish
      end
    ensure
      ENV['OUT'] = previous_out if defined?(previous_out)
    end

    def self.completed?(directory, id)
      video = File.join(directory, "#{id}.mp4")
      timeline = File.join(directory, "#{id}.txt")
      File.file?(video) && File.size(video).positive? && File.file?(timeline) &&
        File.foreach(timeline).any? { _1.match?(/^\s*\d+\s+cue\s+edit-out\s*$/) }
    end
    
    def self.archive_incomplete(directory, id)
      files = %w[mp4 txt png].map { File.join(directory, "#{id}.#{_1}") }.select { File.exist?(_1) }
      return if files.empty?
      target = File.join(directory, 'incomplete', "#{id}-#{Time.now.strftime('%Y%m%d-%H%M%S')}-#{Process.pid}")
      FileUtils.mkdir_p(target)
      files.each { FileUtils.mv(_1, target) }
      puts "Preserved incomplete #{id} take in #{target}"
    end
    
    def self.run(argv)
      options = { directory: File.join(Demo::REPO, 'dist', 'feature-demos'), dry_run: false }
      parser = OptionParser.new do |p|
        p.banner = 'Usage: ruby dev/demo_features.rb [all|FEATURE...] [options]'
        p.on('--list', 'List feature names') { options[:list] = true }
        p.on('--music FILE', 'Compile all completed takes with Advantage Spots after recording') { options[:music] = File.expand_path(_1) }
        p.on('--record-only', 'Record without compiling music') { options[:record_only] = true }
        p.on('--resume', 'Replay completed chapters to restore state, then continue') { options[:resume] = true }
        p.on('--dry-run', 'Print scenes without launching the app') { options[:dry_run] = true }
        p.on('--out DIRECTORY', 'Directory for separate MP4, PNG and timing files') { options[:directory] = File.expand_path(_1) }
        p.on('-h', '--help') { puts p; return }
      end
      parser.parse!(argv)
      if options[:list]
        REGISTRY.each_value { puts "#{_1.id.ljust(15)} #{_1.title}" }
        return
      end
      names = argv.empty? || argv == ['all'] ? REGISTRY.keys : argv
      features = names.map { |id| REGISTRY.fetch(id) { raise Refused, "Unknown feature #{id.inspect}; use --list" } }
      raise Refused, 'Each feature may be named once per run' unless names.uniq == names
      full_suite = names == REGISTRY.keys
      compile = !options[:record_only] && (full_suite || options[:music])
      raise Refused, '--music requires the full suite; use all, or --record-only for selected chapters' if compile && !full_suite
      music = options[:music] || File.expand_path(ENV.fetch('DEMO_MUSIC', MUSIC))
      preview = options[:dry_run] || ENV.key?('DRY_RUN') || ENV.key?('STAGE_ONLY')
      if compile && !preview && !File.file?(music)
        raise Refused, "Soundtrack missing: #{music}; pass --music FILE or --record-only"
      end
      output = File.join(options[:directory], 'compilation.mp4')
      if compile && !preview && File.exist?(output)
        manifest = File.join(options[:directory], 'session.json')
        compatible = File.file?(manifest) && JSON.parse(File.read(manifest)) ==
          { 'version' => SESSION_VERSION, 'features' => names }
        if options[:resume] && compatible && features.all? { completed?(options[:directory], _1.id) }
          puts "Keeping completed compilation #{output}"
          return
        end
        raise Refused, "#{output} exists; choose a new --out directory"
      end
      record_sequence(features, options[:directory], dry_run: options[:dry_run], resume: options[:resume])
      Assembly.compile(options[:directory], music, output) if compile && !preview
    rescue Refused, Editing::Error, Assembly::Error, OptionParser::ParseError => error
      warn "feature demos: #{error.message}"
      exit 1
    end
  end
end
