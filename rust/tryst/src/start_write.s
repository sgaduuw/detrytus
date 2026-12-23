# Printing on the bare machine (docs/tryst.md section 31), in a program
# that prints: both streams are the console.

# tryst_write(stream: Word, p: *const Tryte, n: Word): print the n trytes
# at p, a character at a time.
tryst_write:
        mv    a0, a1
        mv    a1, a2
        j     tryst_panic$print
