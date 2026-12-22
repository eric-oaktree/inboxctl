# frozen_string_literal: true

# ruby dev/swap_paths.rb ONE OTHER
#
# Exchanges two paths in one atomic step, with `renamex_np(2)` and
# RENAME_SWAP. No shell command does that, and it is what makes installing
# over a running copy safe. Exits 3 when the platform or the filesystem
# cannot do it, so the caller can fall back.

require "fiddle"

RENAME_SWAP = 0x0002
UNSUPPORTED = 3

abort "usage: ruby dev/swap_paths.rb ONE OTHER" unless ARGV.size == 2
one, other = ARGV

begin
  swap = Fiddle::Function.new(
    Fiddle::Handle::DEFAULT["renamex_np"],
    [Fiddle::TYPE_VOIDP, Fiddle::TYPE_VOIDP, Fiddle::TYPE_INT],
    Fiddle::TYPE_INT,
  )
rescue Fiddle::DLError
  exit UNSUPPORTED
end

exit if swap.call(one, other, RENAME_SWAP).zero?

errno = Fiddle.last_error
exit UNSUPPORTED if [Errno::ENOTSUP::Errno, Errno::EINVAL::Errno].include?(errno)
abort SystemCallError.new("could not swap #{one} with #{other}", errno).message
