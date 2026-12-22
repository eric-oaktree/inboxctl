# frozen_string_literal: true
require 'minitest/autorun'
require_relative 'assembly'

class AssemblyTest < Minitest::Test
  A = Demo::Assembly

  def test_alignment_holds_the_first_frame_and_preserves_action_speed
    shot = { 'in' => 2, 'out' => 8, 'duration' => 10,
             'align' => { 'source' => 'saved', 'at' => 26 } }
    result = A.timing(shot, [['saved', 6]], source_duration: 12, start: 20, fps: 60)
    assert_in_delta 2, result['lead_hold']
    assert_in_delta 2, result['tail_hold']
    assert_in_delta 26, result['start'] + result['lead_hold'] + 6 - result['in']
    assert_equal 600, result['frames']
  end

  def test_an_action_that_does_not_fit_is_rejected
    shot = { 'in' => 2, 'out' => 8, 'duration' => 5 }
    error = assert_raises(A::Error) { A.timing(shot, [], source_duration: 12, start: 0, fps: 60) }
    assert_match(/exceeds/, error.message)
  end

  def test_an_alignment_that_would_need_negative_padding_is_rejected
    shot = { 'in' => 0, 'out' => 8, 'duration' => 10,
             'align' => { 'source' => 5, 'at' => 4 } }
    assert_raises(A::Error) { A.timing(shot, [], source_duration: 12, start: 0, fps: 30) }
  end

  def test_fractional_slots_do_not_accumulate_frame_rounding_error
    current = 0.0
    frames = 7.times.sum do
      shot = { 'in' => 0, 'out' => 0.1, 'duration' => 0.137 }
      result = A.timing(shot, [], source_duration: 1, start: current, fps: 60)
      current += shot['duration']
      result['frames']
    end
    assert_equal (current * 60).round, frames
  end

  def test_repeated_cues_can_be_selected_with_an_offset
    cues = [['save', 1.2], ['save', 3.6]]
    assert_in_delta 3.4, A.seconds({ 'cue' => 'save', 'occurrence' => 2, 'offset' => -0.2 }, cues)
    assert_raises(A::Error) { A.seconds({ 'cue' => 'save', 'occurrence' => 0 }, cues) }
    assert_raises(A::Error) { A.seconds('missing', cues) }
  end

  def test_invalid_numeric_times_and_ranges_are_rejected
    [Float::NAN, Float::INFINITY, '1.0'].each do |value|
      assert_raises(A::Error) { A.number(value, 'test') }
    end
    [{ 'in' => -1, 'out' => 1 }, { 'in' => 2, 'out' => 1 }, { 'in' => 0, 'out' => 3 }].each do |shot|
      assert_raises(A::Error) { A.timing(shot, [], source_duration: 2, start: 0, fps: 30) }
    end
  end

def test_speed_adjustment_preserves_the_full_source_range
  result = A.timing({ 'in' => 1, 'out' => 21, 'speed' => 2, 'duration' => 12,
    'align' => { 'source' => 11, 'at' => 6 } }, [], source_duration: 22, start: 0, fps: 60)
  assert_in_delta 1, result['lead_hold']
  assert_in_delta 1, result['tail_hold']
  assert_in_delta 21, result['out']
end

# Every slot is handed out, every chapter is on screen, and a chapter
# twice as long as another gets the room for it.
def test_slots_are_shared_out_by_how_long_each_take_runs
  grid = A.grid
  count = grid.length - 1
  assert_operator grid, :==, grid.sort, 'the grid runs forwards'
  assert_equal (A::PHRASES.length - 1) * A::SLOTS_PER_PHRASE + 1, grid.length

  lengths = [10.0, 20.0, 40.0, 10.0]
  given = A.slots(lengths, count)
  assert_equal count, given.sum
  assert(given.all?(&:positive?), "every chapter is in the film: #{given}")
  assert_operator given[2], :>, given[0], 'the long take has the most room'
  # The slot the division leaves over goes to one of them, so two takes
  # of one length are a slot apart at most.
  assert_operator (given[0] - given[3]).abs, :<=, 1, 'takes of one length share it'

  # A take far shorter than the rest still gets a slot of its own.
  short = A.slots([0.5, 60.0, 60.0], count)
  assert_equal count, short.sum
  assert_operator short.first, :>=, 1
end

def test_more_chapters_than_slots_is_refused
  assert_raises(A::Error) { A.slots(Array.new(A.grid.length, 5.0), A.grid.length - 1) }
end

def test_compilation_plan_keeps_every_take_and_covers_one_music_pass
  Dir.mktmpdir('compilation-plan-') do |directory|
    source = File.join(directory, 'source.mp4')
    A.command('ffmpeg', '-v', 'error', '-f', 'lavfi', '-i', 'color=red:s=64x48:r=30:d=1',
              '-c:v', 'libx264', '-pix_fmt', 'yuv420p', source)
    A::ORDER.each_with_index do |id, i|
      FileUtils.cp(source, File.join(directory, "#{id}.mp4"))
      File.write(File.join(directory, "#{id}.txt"), "2000 cue edit-in\n#{(i + 2) * 10000} cue edit-out\n")
    end
    path = File.join(directory, 'edit.json')
    A.compilation_plan(directory, '/tmp/music.mp3', path)
    plan = JSON.parse(File.read(path))
output = File.join(directory, 'compilation.mp4')
cached = "#{output}.edit.json"
File.write(cached, '{"stale":true}')
renderer = A.method(:render)
begin
  A.define_singleton_method(:render) { |edit, _| JSON.parse(File.read(edit)) }
  refreshed = A.compile(directory, '/tmp/music.mp3', output)
  assert_equal plan, refreshed
  backups = Dir["#{cached}.*.previous"]
  assert_equal 1, backups.length
  assert_equal '{"stale":true}', File.read(backups.first)
ensure
  A.define_singleton_method(:render, renderer)
end
    assert_equal A::ORDER.length + 1, plan['shots'].length
    assert_equal plan['shots'][-2]['video'], plan['shots'].last['video']
    assert_in_delta A::CLOSING, plan['shots'].sum { _1['duration'] }
    assert_equal A::ORDER, plan['shots'].take(A::ORDER.length).map { File.basename(_1['video'], '.mp4') }
    plan['shots'].each do |shot|
      assert_equal 0, shot['in']
      assert_in_delta 1, shot['out']
      result = A.timing(shot, [], source_duration: 100, start: 0, fps: 60)
      assert_operator result['tail_hold'], :>=, 0
    end
  end
end

  def test_encoding_joins_clips_with_the_requested_holds_and_audio
    Dir.mktmpdir('demo assembly ') do |dir|
      red, blue, music = %w[red.mp4 blue.mp4 music.wav].map { File.join(dir, _1) }
      [[red, 'red'], [blue, 'blue']].each do |file, color|
        A.command('ffmpeg', '-v', 'error', '-f', 'lavfi', '-i', "color=#{color}:s=64x48:r=30:d=1",
                  '-c:v', 'libx264', '-pix_fmt', 'yuv420p', file)
      end
      A.command('ffmpeg', '-v', 'error', '-f', 'lavfi', '-i', 'sine=frequency=440:duration=4', music)
      plan = File.join(dir, 'edit.json')
      File.write(plan, JSON.generate({ 'fps' => 30, 'music' => music, 'shots' => [
        { 'video' => red, 'in' => 0, 'out' => 0.5, 'duration' => 1.5,
          'align' => { 'source' => 0.25, 'at' => 0.75 } },
        { 'video' => blue, 'in' => 0.2, 'out' => 0.8, 'duration' => 1, 'speed' => 2 },
      ] }))
      output = File.join(dir, 'finished.mp4')
      A.render(plan, output)
      info = A.probe(output)
      assert_equal 75, info['streams'].find { _1['codec_type'] == 'video' }['nb_frames'].to_i
      assert info['streams'].any? { _1['codec_type'] == 'audio' }
      assert_in_delta 2.5, info['format']['duration'].to_f, 0.04
      [0.1, 1.4, 1.6, 2.4].each_with_index do |time, i|
        bytes = A.command('ffmpeg', '-v', 'error', '-ss', time.to_s, '-i', output,
                          '-frames:v', '1', '-vf', 'scale=1:1', '-f', 'rawvideo', '-pix_fmt', 'rgb24', '-')
        r, _, b = bytes.bytes
        i < 2 ? assert_operator(r, :>, b + 100) : assert_operator(b, :>, r + 100)
      end
      assert_raises(A::Error) { A.render(plan, output) }
    end
  end
end
