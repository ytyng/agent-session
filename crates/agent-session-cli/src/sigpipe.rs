/// `agent-session-cwd | head` で panic しないように、SIGPIPE を標準の動作に戻す。
pub fn reset() {
    unsafe extern "C" {
        fn signal(signum: i32, handler: usize) -> usize;
    }
    const SIGPIPE: i32 = 13;
    const SIG_DFL: usize = 0;
    unsafe { signal(SIGPIPE, SIG_DFL) };
}
