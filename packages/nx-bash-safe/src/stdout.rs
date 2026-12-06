use std::io::{self, Write};

pub fn emit(text: &str) -> io::Result<()> {
    write_to(&mut io::stdout().lock(), text)
}

pub fn finish(text: &str, code: i32) -> i32 {
    match emit(text) {
        Ok(()) => code,
        Err(error) => {
            eprintln!("stdout: {error}");
            1
        }
    }
}

fn write_to(w: &mut impl Write, text: &str) -> io::Result<()> {
    match w.write_all(text.as_bytes()).and_then(|()| w.flush()) {
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::write_to;
    use std::io::{self, Write};

    struct Failing(io::ErrorKind);

    impl Write for Failing {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(self.0.into())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_closed_reader_is_not_an_error() {
        assert!(write_to(&mut Failing(io::ErrorKind::BrokenPipe), "x").is_ok());
    }

    #[test]
    fn other_write_errors_still_fail() {
        assert!(write_to(&mut Failing(io::ErrorKind::PermissionDenied), "x").is_err());
    }

    #[test]
    fn bytes_pass_through_unchanged() {
        let mut buf = Vec::new();
        write_to(&mut buf, "a\nb").unwrap();
        assert_eq!(buf, b"a\nb");
    }
}
