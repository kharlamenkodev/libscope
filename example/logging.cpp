int verbosity();
int calls = 0;
void log_error() { calls += verbosity(); }
