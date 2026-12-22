# frozen_string_literal: true
require 'minitest/autorun'
require 'tmpdir'
require 'socket'
require_relative '../demo_features'

class FeatureSuiteTest < Minitest::Test
  def with_session
    Dir.mktmpdir('feature-suite-') do |directory|
      source = File.join(directory, 'source')
      FileUtils.mkdir_p(File.join(source, 'config', 'inboxctl'))
      config = "[general]\neditor = \"kak\"\n[ui]\ntheme = \"dark\"\n[[accounts]]\nname = \"demo\"\nemail_address = \"me@example.test\"\n"
      File.write(File.join(source, 'config', 'inboxctl', 'config.toml'), config)
      %w[rules display-rules].each { File.write(File.join(source, 'config', 'inboxctl', _1), 'original') }
      Demo::DisplayClip.command('sqlite3', File.join(source, 'mail.db'), <<~SQL)
        CREATE TABLE messages(id INTEGER PRIMARY KEY, subject TEXT, to_addrs TEXT, flags INTEGER, imap_uid INTEGER);
        CREATE TABLE message_text(message_id INTEGER, body_text TEXT);
      SQL
      snapshot = Demo::Snapshot.new(File.join(directory, 'take'), source: source)
      settings = Struct.new(:snapshot, :keep, :geometry).new(snapshot, false, '1440x900+0+0')
      session = Demo::Features::Session.new(settings)
      session.feature = Demo::Features::REGISTRY.fetch('compose')
      session.send(:stage)
      yield session, source, config
    end
  end

  def test_stage_prepares_only_the_take_and_preserves_accounts_and_theme
    with_session do |session, source, original|
      assert_equal original, File.read(File.join(source, 'config', 'inboxctl', 'config.toml'))
      assert_equal 'original', File.read(File.join(source, 'config', 'inboxctl', 'rules'))
      prepared = File.read(session.snapshot.config_file('inboxctl', 'config.toml'))
      assert_includes prepared, 'editor = "emacs-internal"'
      assert_includes prepared, 'email_address = "me@example.test"'
      assert_includes prepared, 'theme = "dark"'
      assert_includes prepared, 'from = "me@example.test"'
      assert_includes prepared, '[[accounts.identities]]'
      assert_empty File.read(session.snapshot.config_file('inboxctl', 'rules'))
      # The rules the source carried are gone; the one the newsletters
      # need to draw their pictures is written in their place.
      display = File.read(session.snapshot.config_file('inboxctl', 'display-rules'))
      refute_includes display, 'original'
      assert_equal Demo::Features::SAFE_RULE, display
      Demo::Features::NEWSLETTERS.each { assert_includes display, _1 }
    end
  end

def test_recording_identity_replaces_extra_headers_without_changing_source
  with_session do |session, source, config|
    path = File.join(source, 'config', 'inboxctl', 'config.toml')
    original = config + <<~TOML
      [[accounts.identities]]
      name = "Old sender"
      from = "old@example.test"
      signature = "Old signature"
      [accounts.identities.options]
      organization = "Old organization"
    TOML
    File.write(path, original)
    session.send(:stage)
    prepared = File.read(session.snapshot.config_file('inboxctl', 'config.toml'))
    assert_equal original, File.read(path)
    assert_equal 1, prepared.scan('[[accounts.identities]]').length
    assert_includes prepared, 'from = "me@example.test"'
    refute_includes prepared, 'Old signature'
    refute_includes prepared, 'Old organization'
  end
end

  def test_draft_verification_requires_correct_content_and_a_single_local_draft
    with_session do |session, _, _|
      db = session.snapshot.db
      Demo::DisplayClip.command('sqlite3', db, <<~SQL)
        INSERT INTO messages VALUES(1,'Review','avery@xlii.space',8,NULL);
        INSERT INTO message_text VALUES(1,'Hi Avery, please review.');
      SQL
      assert_equal 1, session.verify_draft('Review', recipient: 'avery@xlii.space', includes: ['please review'])['id']
      assert_raises(Demo::Refused) { session.verify_draft('Review', recipient: 'wrong@example.test', includes: ['please review']) }
      assert_raises(Demo::Refused) { session.verify_draft('Review', recipient: 'avery@xlii.space', includes: ['missing sentence']) }
      Demo::DisplayClip.command('sqlite3', db, 'UPDATE messages SET imap_uid=10;')
      assert_raises(Demo::Refused) { session.verify_draft('Review', recipient: 'avery@xlii.space', includes: ['please review']) }
      Demo::DisplayClip.command('sqlite3', db, 'UPDATE messages SET imap_uid=NULL, flags=0;')
      assert_raises(Demo::Refused) { session.verify_draft('Review', recipient: 'avery@xlii.space', includes: ['please review']) }
    end
  end

  def test_recording_can_start_on_a_personal_computer
    Dir.mktmpdir('local-feature-recording-') do |directory|
      events = []
      session = Object.new
      session.singleton_class.attr_accessor :feature
      %i[start prepare start_recording wait cue play screenshot stop_recording finish].each do |name|
        session.define_singleton_method(name) { |*_| events << name }
      end
      feature = Demo::Features::Feature.new(id: 'local', title: 'Local take', scenes: ->(_) { [] })
      hostname = Socket.method(:gethostname)
      begin
        Demo::Features::Session.define_singleton_method(:new) { |_| session }
        Socket.define_singleton_method(:gethostname) { 'personal-computer' }
        Demo::Features.record(feature, directory)
      ensure
        Demo::Features::Session.singleton_class.remove_method(:new)
        Socket.define_singleton_method(:gethostname, hostname)
      end
      assert_includes events, :start_recording
      assert_includes events, :stop_recording
      assert_equal :finish, events.last
    end
  end

def test_sender_comes_from_an_enabled_account_not_the_empty_form
  with_session do |session, _, _|
    File.write(session.snapshot.config_file('inboxctl', 'config.toml'), <<~TOML)
      [[accounts]]
      enabled = false
      email_address = "disabled@example.test"
      [[accounts]]
      name = "Work"
      email_address = "alexander@inboxctl.com"
      enabled = true
      [accounts.incoming]
      username = "unrelated"
    TOML
    assert_equal 'alexander@inboxctl.com', session.sender_address
  end
end

def test_resume_keeps_completed_recordings_and_preserves_failed_ones
  Dir.mktmpdir('resume-demo-') do |directory|
    video = File.join(directory, 'compose.mp4')
    timeline = File.join(directory, 'compose.txt')
    File.write(video, 'recorded bytes')
    File.write(timeline, "100 cue body-written\n200 end\n")
    refute Demo::Features.completed?(directory, 'compose')
    Demo::Features.archive_incomplete(directory, 'compose')
    refute File.exist?(video)
    archived = Dir[File.join(directory, 'incomplete', '*', 'compose.mp4')]
    assert_equal ['recorded bytes'], archived.map { File.read(_1) }
    File.write(video, 'complete bytes')
    File.write(timeline, "100 cue edit-in\n200 cue edit-out\n300 end\n")
    assert Demo::Features.completed?(directory, 'compose')
    feature = Demo::Features::Feature.new(id: 'compose', scenes: ->(_) { raise 'must skip setup' })
    Demo::Features.record(feature, directory, resume: true)
    assert_equal 'complete bytes', File.read(video)
  end
end

class DraftReaderSession < Demo::Features::Session
  attr_reader :edits

  def initialize
    super(Object.new)
    @selected = nil
    @composing = false
    @edits = 0
  end

  def status
    { 'selected' => @selected && { 'id' => @selected }, 'open' => { 'composing' => @composing } }
  end

  def press(*keys, **)
    @selected = 42 if keys == ['shift-k']
    if keys.first == 'n'
      raise 'Edited before selecting the draft' unless @selected == 42
      raise 'Typed into an open composer' if @composing
      @edits += 1
      @composing = true if @edits == 2
    end
  end

  def wait(*) = nil
end

def test_reopening_selects_the_saved_draft_and_waits_for_its_body
  session = DraftReaderSession.new
  session.reopen_draft(42)
  assert_equal 42, session.status.dig('selected', 'id')
  assert session.status.dig('open', 'composing')
  assert_equal 2, session.edits
end

# Tab belongs to the suggestion list while it is up, so a take that walks
# on from a recipient has to put the list away first, and only then.
def test_the_recipient_suggestions_are_put_away_before_the_form_is_walked
  [true, false].each do |offered|
    session = Demo::Features::Session.new(Object.new)
    completing = offered
    keys = []
    session.define_singleton_method(:status) { { 'open' => { 'completing' => completing } } }
    session.define_singleton_method(:press) do |*pressed, **|
      keys.concat(pressed)
      completing = false if pressed.include?('escape')
    end
    session.define_singleton_method(:wait_until) do |_what, **, &settled|
      20.times { break if settled.call(status) }
    end
    session.dismiss_suggestions
    assert_equal(offered ? ['escape'] : [], keys, "suggestions up: #{offered}")
  end
end

# A chapter that opens a message it can name walks the selection to it,
# so nothing has to be searched for and no row number is written down.
def test_the_selection_walks_to_the_sender_a_chapter_names
  session = Demo::Features::Session.new(Object.new)
  senders = ['ci@inboxctl.com', 'newsletters@nautil.us', 'mira@inboxctl.com']
  at = 0
  session.define_singleton_method(:status) do
    { 'selected' => { 'id' => at + 1, 'from' => senders[at] } }
  end
  session.define_singleton_method(:press) { |*| at += 1 }
  session.define_singleton_method(:wait_until) { |*, **| nil }
  session.select_from('nautil.us')
  assert_equal 1, at, 'stopped on the newsletter'

  session.define_singleton_method(:press) { |*| nil }
  assert_raises(Demo::Refused) { session.select_from('nobody.example', limit: 3) }
end

def test_folder_picker_reopens_after_sidebar_refresh
  session = Demo::Features::Session.new(Object.new)
  path = 'GitHub/owner/repo'
  picker = false
  opens = 0
  title = 'search results'
  session.define_singleton_method(:status) do
    { 'open' => { 'picker' => picker }, 'view' => { 'title' => title, 'rows' => 12 } }
  end
  session.define_singleton_method(:press) do |key|
    case key
    when 'g'
      raise 'Picker was already open' if picker
      picker = true
      opens += 1
    when 'escape' then picker = false
    when 'enter'
      if opens >= 2
        picker = false
        title = "/#{path}"
      end
    end
  end
  session.define_singleton_method(:type_text) { |_| raise 'Picker is closed' unless picker }
  session.define_singleton_method(:wait) { |_| nil }
  session.folder(path)
  assert_equal 2, opens
  assert_equal "/#{path}", title
  refute picker
end

  # The compilation gives shot `i` the music slot `i`, so a chapter the
  # registry carries in another order than the assembly would be cut over
  # the wrong phrase.
  def test_the_chapters_are_registered_in_the_order_the_compilation_cuts_them
    assert_equal Demo::Assembly::ORDER, Demo::Features::REGISTRY.keys
  end

  # A chapter set up as `:current` reads the view the chapter before it
  # left, which the first chapter of a session has nothing to be.
  def test_no_chapter_opens_the_session_on_a_view_it_expects_to_find
    first = Demo::Features::REGISTRY.values.first
    refute_equal :current, first.setup, "#{first.id} records first"
  end

  def test_each_feature_constructs_scenes_without_running_the_app
    Demo::Features::REGISTRY.each_value do |feature|
      settings = Object.new
      session = Demo::Features::Session.new(settings)
      session.feature = feature
      scenes = feature.scenes.call(session)
      assert_operator scenes.length, :>, 1
      assert scenes.all?(&:live?)
    end
  end
  # A reply keeps the subject of the message it answers, so the original
  # and every other message of the thread answer the same query. The saved
  # draft is the one the take wrote, and its Markdown has to be in it as
  # the characters that were typed.
  def test_reply_verification_reads_the_saved_draft_and_not_the_message_it_answers
    with_session do |session, _, _|
      db = session.snapshot.db
      Demo::DisplayClip.command('sqlite3', db, <<~SQL)
        INSERT INTO messages VALUES(1,'Invoice 4471','billing@example.test',0,11);
        INSERT INTO message_text VALUES(1,'The amount due is 3 480,00 PLN.');
        INSERT INTO messages VALUES(2,'Re: Invoice 4471','billing@example.test',8,NULL);
        INSERT INTO message_text VALUES(2,'## Before we pay' || char(10) || 'the **purchase order** number is missing');
      SQL
      found = session.verify_reply('Re: Invoice', includes: ['## Before we pay', '**purchase order**'])
      assert_equal 2, found['id']
      assert_raises(Demo::Refused) { session.verify_reply('Re: Invoice', includes: ['[a link](https://example.test)']) }
      assert_raises(Demo::Refused) { session.verify_reply('Nothing answers this', includes: []) }
      Demo::DisplayClip.command('sqlite3', db, 'UPDATE messages SET imap_uid=12 WHERE id=2;')
      assert_raises(Demo::Refused) { session.verify_reply('Re: Invoice', includes: ['## Before we pay']) }
    end
  end
end
