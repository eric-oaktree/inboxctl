# frozen_string_literal: true
Demo::Features.define('themes', 'Change themes and restore the opening colors', setup: :current) do |s|
  [
    s.shot('Show the opening theme') { s.wait(3) },
    s.shot('Save each theme and show its colors') do
      themes = Dir.glob(s.snapshot.config_file('inboxctl', 'themes', '*.toml'))
                  .map { File.basename(_1).sub(/(\.default)?\.toml\z/, '') }.uniq.sort
      raise Demo::Refused, 'No themes were materialized in the snapshot' if themes.empty?
      opened = s.status.fetch('theme')
      themes = (themes - [opened]) + [opened]
      editor = s.edit(:settings)
      themes.each do |theme|
        editor.set('theme', theme, table: 'ui')
        s.wait(0.5); editor.save
        s.cue("theme-#{theme}-key", timed_by: :last_key)
        s.wait_until("theme #{theme}") { _1['theme'] == theme }
        s.wait(2.5)
      end
      editor.close; s.cue('themes-finished'); s.wait(3)
    end,
  ]
end
