#define _GNU_SOURCE
#include <stdbool.h>
#include <stdio.h>
#include <string.h>

static bool contains_token(const unsigned char *buf, size_t len, const char *tok) {
    size_t tlen = strlen(tok);
    if (tlen == 0 || len < tlen) return false;
    return memmem(buf, len, tok, tlen) != NULL;
}

int main(void) {
    const unsigned char stream[] = "noise\r\nREADY\r\nACK\r\npayload_frame_01";
    size_t len = sizeof(stream) - 1U;
    printf("has_ready=%d has_ack=%d\n",
           contains_token(stream, len, "READY") ? 1 : 0,
           contains_token(stream, len, "ACK") ? 1 : 0);
    return 0;
}
