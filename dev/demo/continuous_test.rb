# frozen_string_literal: true
require 'minitest/autorun'
require 'tmpdir'
require_relative '../demo_features'

class ContinuousDemoTest < Minitest::Test
  F = Demo::Features

  class MemorySession < F::Session
    attr_reader :events, :value
    def initialize(settings)
      super
      @events = []
      @value = ''
    end
    def start = @events << :start
    def prepare = @events << [:prepare, feature.id, !!@recording]
    def status = { 'view' => { 'title' => 'test', 'rows' => 1, 'marked' => 0 } }
    def control(*args, **)
      if args.take(2) == %w[video start]
        File.write(args[2], 'encoded frames')
      end
      args.take(2) == %w[video stop] ? '{"frames":1,"seconds":1,"width":64,"height":48}' : ''
    end
    def screenshot(*) = nil
    def add(id) = @value += id
    def finish
      @events << :finish
      super
    end
  end

  def with_factory
    sessions = []
    original = F::Session.method(:new)
    F::Session.define_singleton_method(:new) do |settings|
      instance = MemorySession.allocate
      instance.send(:initialize, settings)
      sessions << instance
      instance
    end
    yield sessions
  ensure
    F::Session.define_singleton_method(:new, original)
  end

  def test_chapters_share_state_and_resume_replays_predecessors
    Dir.mktmpdir do |directory|
      fail_second = true
      observed = []
      features = %w[a b].map do |id|
        F::Feature.new(id: id, title: id, scenes: ->(session) {
          [Demo::Scene.live(id) do
            observed << session.value.dup
            session.add(id)
            raise Demo::Refused, 'interrupted' if id == 'b' && fail_second
          end]
        })
      end
      with_factory do |sessions|
        assert_raises(Demo::Refused) { F.record_sequence(features, directory) }
        assert_equal 1, sessions.length
        assert_equal ['', 'a'], observed
        assert F.completed?(directory, 'a')
        refute F.completed?(directory, 'b')
        saved_timeline = File.read(File.join(directory, 'a.txt'))
        fail_second = false
        observed.clear
        F.record_sequence(features, directory, resume: true)
        assert_equal ['', 'a'], observed
        assert_equal saved_timeline, File.read(File.join(directory, 'a.txt'))
        assert F.completed?(directory, 'b')
        assert_equal [:start, [:prepare, 'a', false], [:prepare, 'b', true], :finish], sessions.last.events
        F.record_sequence(features, directory, resume: true)
        assert_equal 2, sessions.length
      end
    end
  end

  def test_related_queries_only_type_and_remove_the_changed_suffix
    session = F::Session.new(Object.new)
    query = ''
    title = '/INBOX'
    keys = []
    typed = []
    session.define_singleton_method(:status) { { 'view' => { 'title' => title, 'rows' => 8 }, 'open' => {} } }
    session.define_singleton_method(:press) do |*presses, **|
      keys.concat(presses)
      presses.each do |key|
        query = title + ' ' if key == '/'
        query = '' if key == 'ctrl-u'
        query = query[0...-1] if key == 'backspace'
        title = query.rstrip if key == 'enter'
      end
    end
    session.define_singleton_method(:type_text) { |text| typed << text; query += text }
    session.define_singleton_method(:wait) { |_| nil }
    session.query('from:Alex')
    typed.clear; keys.clear
    session.query('from:Alex subject:review')
    assert_equal ['subject:review'], typed
    refute_includes keys, 'ctrl-u'
    typed.clear; keys.clear
    session.query('from:Alex')
    assert_empty typed
    assert_equal ' subject:review '.length, keys.count('backspace')
    assert_equal 'from:Alex', title
  end

  # The chapter table divides the soundtrack that ships with the
  # repository: a replacement of another length would leave music over no
  # shot, or a shot over no music.
  def test_the_shipped_soundtrack_is_as_long_as_the_chapters_cut_it
    skip "no soundtrack in the working copy: #{F::MUSIC}" unless File.file?(F::MUSIC)
    seconds = Float(Demo::Assembly.probe(F::MUSIC).fetch('format').fetch('duration'))
    assert_in_delta Demo::Assembly::CHAPTERS.last, seconds, 0.5
  end

  def test_all_compiles_with_the_default_music_after_recording
    Dir.mktmpdir do |directory|
      music = File.join(directory, 'music.mp3')
      File.write(music, 'test soundtrack')
      previous = ENV['DEMO_MUSIC']
      ENV['DEMO_MUSIC'] = music
      phases = []
      recorder = F.method(:record_sequence)
      compiler = Demo::Assembly.method(:compile)
      begin
        F.define_singleton_method(:record_sequence) { |*args, **| phases << :record }
        Demo::Assembly.define_singleton_method(:compile) { |_, song, out| phases << [:compile, song, out] }
        F.run(['all', '--out', directory])
        assert_equal [:record, [:compile, music, File.join(directory, 'compilation.mp4')]], phases
        phases.clear
        F.run(['all', '--record-only', '--out', directory])
        assert_equal [:record], phases
      ensure
        ENV['DEMO_MUSIC'] = previous
        F.define_singleton_method(:record_sequence, recorder)
        Demo::Assembly.define_singleton_method(:compile, compiler)
      end
    end
  end
end
