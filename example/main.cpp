#include <cstdio>

extern int calls;
void run();
void reload();

int main() {
    run();
    reload();
    std::printf("log_calls=%d\n", calls);
    return calls != 2;
}
