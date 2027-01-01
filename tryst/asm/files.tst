// Where source files come from: the target implements it
// (`resolve` in source.rs, and reading).

pub trait Files {
    // `path` from the root, its links and `..` followed: one name for a
    // file, whichever way it is reached.
    fn real(inout self, path: [Tryte]) -> String;

    // The text of the file at `path`, or why it cannot be read: `No such
    // file or directory`, in these words, if there is none.
    fn read(inout self, path: [Tryte]) -> Result[String, String];
}
