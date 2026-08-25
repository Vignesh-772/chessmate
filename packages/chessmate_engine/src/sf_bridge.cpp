// A C bridge that lets Dart talk UCI to an in-process Stockfish.
//
// Stockfish is a program, not a library: it reads commands from stdin and
// writes to stdout. The usual way to embed it is to dup2() a pipe over the
// process's real file descriptors, but that hijacks stdout for the whole
// application — any native library that logs to stdout would then land in the
// middle of our UCI stream and confuse the parser.
//
// Instead we swap the stream buffers behind std::cin and std::cout for
// in-memory queues. Stockfish is unmodified and still just reads std::cin; only
// where those characters come from changes. Nothing process-wide is touched.

#include <condition_variable>
#include <cstdlib>
#include <cstring>
#include <deque>
#include <iostream>
#include <mutex>
#include <streambuf>
#include <string>
#include <thread>

#include "stockfish/bitboard.h"
#include "stockfish/endgame.h"
#include "stockfish/position.h"
#include "stockfish/search.h"
#include "stockfish/thread.h"
#include "stockfish/tt.h"
#include "stockfish/uci.h"

namespace PSQT {
void init();
}

namespace {

// A queue of whole lines that blocks readers until there is something to read.
class LineQueue {
   public:
    void push(std::string line) {
        {
            std::lock_guard<std::mutex> lock(mutex_);
            if (closed_) return;
            lines_.push_back(std::move(line));
        }
        ready_.notify_one();
    }

    // Returns false once the queue is closed and drained.
    bool pop(std::string& out) {
        std::unique_lock<std::mutex> lock(mutex_);
        ready_.wait(lock, [this] { return !lines_.empty() || closed_; });
        if (lines_.empty()) return false;
        out = std::move(lines_.front());
        lines_.pop_front();
        return true;
    }

    void close() {
        {
            std::lock_guard<std::mutex> lock(mutex_);
            closed_ = true;
        }
        ready_.notify_all();
    }

   private:
    std::mutex              mutex_;
    std::condition_variable ready_;
    std::deque<std::string> lines_;
    bool                    closed_ = false;
};

// Feeds Stockfish's std::cin from a LineQueue, one line at a time.
class QueueInBuf: public std::streambuf {
   public:
    explicit QueueInBuf(LineQueue& queue) :
        queue_(queue) {}

   protected:
    int_type underflow() override {
        if (gptr() < egptr()) return traits_type::to_int_type(*gptr());

        std::string line;
        if (!queue_.pop(line)) return traits_type::eof();  // closed: Stockfish quits

        // getline needs the terminator to know the line ended.
        current_ = std::move(line) + '\n';
        // &current_[0] rather than .data(): the non-const data() overload only
        // arrived in C++17, and this target builds at 14.
        char* begin = &current_[0];
        setg(begin, begin, begin + current_.size());
        return traits_type::to_int_type(*gptr());
    }

   private:
    LineQueue&  queue_;
    std::string current_;
};

// Collects Stockfish's std::cout into whole lines.
class QueueOutBuf: public std::streambuf {
   public:
    explicit QueueOutBuf(LineQueue& queue) :
        queue_(queue) {}

   protected:
    int_type overflow(int_type ch) override {
        if (traits_type::eq_int_type(ch, traits_type::eof())) return ch;
        const char c = traits_type::to_char_type(ch);
        if (c == '\n') {
            queue_.push(std::move(pending_));
            pending_.clear();
        } else if (c != '\r') {
            pending_.push_back(c);
        }
        return ch;
    }

   private:
    LineQueue&  queue_;
    std::string pending_;
};

LineQueue  to_engine;
LineQueue  from_engine;
QueueInBuf in_buf(to_engine);
QueueOutBuf out_buf(from_engine);

std::thread engine_thread;
std::mutex  start_mutex;
bool        started = false;

void run_engine() {
    std::cin.rdbuf(&in_buf);
    std::cout.rdbuf(&out_buf);

    // The same initialisation Stockfish's own main() performs, in the same
    // order. Kept here rather than vendoring main.cpp so a version bump is a
    // clean re-copy of upstream sources.
    UCI::init(Options);
    PSQT::init();
    Bitboards::init();
    Position::init();
    Bitbases::init();
    Endgames::init();
    Threads.set(size_t(Options["Threads"]));
    Search::clear();

    char  program[] = "stockfish";
    char* argv[]    = {program, nullptr};
    UCI::loop(1, argv);  // argc == 1 makes it read std::cin until EOF

    Threads.set(0);
    from_engine.close();
}

char* duplicate(const std::string& s) {
    char* out = static_cast<char*>(std::malloc(s.size() + 1));
    if (out == nullptr) return nullptr;
    std::memcpy(out, s.c_str(), s.size() + 1);
    return out;
}

}  // namespace

// `used` as well as `visibility`: on iOS this is linked statically into the app
// binary and nothing in Dart references these at link time, so without it the
// linker is entitled to drop them and DynamicLibrary.process() finds nothing.
#define CHESSMATE_EXPORT __attribute__((visibility("default"))) __attribute__((used))

extern "C" {

// Starts the engine thread. Safe to call more than once; only the first starts it.
CHESSMATE_EXPORT void chessmate_sf_start() {
    std::lock_guard<std::mutex> lock(start_mutex);
    if (started) return;
    started       = true;
    engine_thread = std::thread(run_engine);
    engine_thread.detach();
}

// Queues one UCI command. The trailing newline is added for you.
CHESSMATE_EXPORT void chessmate_sf_send(const char* line) {
    if (line == nullptr) return;
    to_engine.push(std::string(line));
}

// Blocks until the engine emits a line. Returns a malloc'd string the caller
// must release with chessmate_sf_free, or nullptr once the engine has stopped.
CHESSMATE_EXPORT char* chessmate_sf_read() {
    std::string line;
    if (!from_engine.pop(line)) return nullptr;
    return duplicate(line);
}

CHESSMATE_EXPORT void chessmate_sf_free(char* line) {
    std::free(line);
}

// Asks the engine to quit. The reader unblocks with nullptr once it has.
CHESSMATE_EXPORT void chessmate_sf_shutdown() {
    to_engine.push("quit");
    to_engine.close();
}

}  // extern "C"
