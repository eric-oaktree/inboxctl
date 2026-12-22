# frozen_string_literal: true
module Demo::Features
  # What the list draws, in order. The first arrangement pushes everything
  # after `|` against the pane's right edge; the second adds the custom
  # column the display rules fill, against that same edge. The third is
  # what the application ships, which the chapter puts back before the
  # rest of the film goes on.
  RIGHT_EDGE_FORMAT = '[["unread", "flag"], "-from", "subject", "|", "attachment", "folder", "-date"]'
  VERDICT_COLUMN = ', "-:run"]'
  DEFAULT_FORMAT = '[["unread", "flag"], "date", "from", "subject"]'

  # The run verdict moves into a column of its own, and the subject goes
  # back to the words the sender wrote. The color stays on the subject, so
  # a failed run is still red across the row. Only the action changes:
  # `was` is what the display rules chapter wrote, `now` what it becomes.
  VERDICT_COLUMNS = {
    'Run succeeded' => { was: 'prefix:msg PASS', now: 'column :run PASS', color: 'green' },
    'Run failed' => { was: 'prefix:msg FAIL', now: 'column :run FAIL', color: 'red' },
  }.freeze

  # Corrects the verdict the display rules chapter wrote, and writes the
  # whole rule when the file carries none: the chapter runs after that one
  # in the suite, and on its own when a single take is being remade.
  def self.rewrite_rule(editor, subject, change)
    return editor.correct(change[:was], change[:now]) if editor.line_of(change[:was])

    editor.append_line("#{GITHUB} subject:\"#{subject}\" -> " \
                       "#{change[:now]}, color:msg #{change[:color]}")
  end
end

Demo::Features.define('columns', 'Rearrange the list and give the run verdict its own column', setup: :current) do |s|
  [
    s.shot('Show the columns the list opens with') { s.wait(2) },
    s.shot('Send the folder and the date to the right edge') do
      editor = s.edit(:settings)
      editor.set('message_list_format', Demo::Features::RIGHT_EDGE_FORMAT, table: 'ui', quoted: false)
      s.cue('format-written'); s.wait(0.8)
      editor.save; s.cue('format-save-key', timed_by: :last_key)
      editor.close; s.wait(2.5)
    end,
    s.shot('Move the run verdict out of the subject') do
      editor = s.edit(:display_rules)
      Demo::Features::VERDICT_COLUMNS.each do |subject, change|
        Demo::Features.rewrite_rule(editor, subject, change)
        s.wait(0.6)
      end
      s.cue('column-rules-written')
      editor.save; s.cue('column-rules-key', timed_by: :last_key)
      editor.close; s.wait(1.5)
    end,
    s.shot('Give the verdict a column of its own') do
      editor = s.edit(:settings)
      # The line is already written: the column is added to its end
      # instead of the whole arrangement being typed again.
      editor.go_to(/message_list_format/)
      editor.line_end
      editor.backspace(1)
      editor.type(Demo::Features::VERDICT_COLUMN)
      s.wait(0.6)
      editor.save; s.cue('column-added-key', timed_by: :last_key)
      editor.close; s.cue('verdict-column'); s.wait(2.5)
    end,
    s.shot('Read the list with the new columns') do
      2.times { s.select_next; s.wait(0.8) }
      s.wait(1.5)
    end,
    s.shot('Put the list back') do
      editor = s.edit(:settings)
      editor.set('message_list_format', Demo::Features::DEFAULT_FORMAT, table: 'ui', quoted: false)
      s.wait(0.5)
      editor.save; s.cue('format-restored', timed_by: :last_key)
      editor.close; s.wait(2)
    end,
  ]
end
