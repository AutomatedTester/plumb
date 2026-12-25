# frozen_string_literal: true

require_relative "constants"

module SpulProbe
  # Makes the runtime's random numbers follow the world's seed: Kernel#rand,
  # Random and what shuffles or samples with it, and SecureRandom, whose
  # bytes come from Random.urandom.
  #
  # Each process draws numbers of its own, or a web server and its job
  # runner would make the same ids: they are seeded from the world's seed,
  # the program the process runs, and which fork of its parent it is.
  module SeededRandom
    REAL_NEW = Class.instance_method(:new)
    REAL_SRAND = Kernel.instance_method(:srand)

    module Bytes
      def random_bytes(count) = SeededRandom.bytes(count)
      def pseudo_bytes(count) = SeededRandom.bytes(count)
    end

    class << self
      def install(seed)
        @names = [seed, File.basename($PROGRAM_NAME), ARGV.first]
        reseed
        verbose, $VERBOSE = $VERBOSE, nil
        install_random
        install_srand
        # OpenSSL has a generator of its own, which encrypted cookies use.
        Constants.on("OpenSSL::Random") { |random| random.singleton_class.prepend(Bytes) }
      ensure
        $VERBOSE = verbose
      end

      # In the `nth` child this process forked.
      def after_fork(nth)
        @names += [nth]
        reseed
      end

      def bytes(count) = @generator.bytes(count)

      def seed = @generator.rand(1 << 128)

      private

      def reseed
        @generator = REAL_NEW.bind_call(Random, number(*@names, "generator"))
        REAL_SRAND.bind_call(self, number(*@names))
      end

      # A seed as long as what it is made of.
      def number(*names) = names.map(&:to_s).join("\0").unpack1("H*").to_i(16)

      def install_random
        Random.define_singleton_method(:urandom) { |count| SeededRandom.bytes(count) }
        Random.define_singleton_method(:new_seed) { SeededRandom.seed }
        Random.define_singleton_method(:new) do |*args|
          args = [SeededRandom.seed] if args.empty?
          REAL_NEW.bind_call(self, *args)
        end
      end

      def install_srand
        srand = lambda do |*args|
          args = [SeededRandom.seed] if args.empty?
          REAL_SRAND.bind_call(self, *args)
        end
        Kernel.define_method(:srand, &srand)
        Kernel.send(:private, :srand)
        Kernel.define_singleton_method(:srand, &srand)
        Random.define_singleton_method(:srand, &srand)
      end
    end
  end
end
