#include <unity.h>
#include <string.h>
#include "serial_line.h"

static SerialLine line;

void setUp(void) { line = SerialLine{}; }
void tearDown(void) {}

// The last line `s` completes, or nullptr.
static const char* feed(const char* s) {
    const char* out = nullptr;
    for (; *s; s++) {
        const char* r = serial_line_push(&line, *s);
        if (r) out = r;
    }
    return out;
}

static void test_line_ends_at_newline(void) {
    TEST_ASSERT_NULL(feed("info"));
    TEST_ASSERT_EQUAL_STRING("info", feed("\n"));
}

static void test_blank_lines_are_skipped(void) {
    TEST_ASSERT_NULL(feed("\n\r\n"));
    TEST_ASSERT_EQUAL_STRING("ping", feed("ping\r\n"));
}

static void test_a_full_payload_fits(void) {
    for (int i = 0; i < 500; i++) TEST_ASSERT_NULL(serial_line_push(&line, 'x'));
    const char* r = feed("\n");
    TEST_ASSERT_NOT_NULL(r);
    TEST_ASSERT_EQUAL_UINT(500, strlen(r));
}

static void test_an_overlong_line_is_dropped_whole(void) {
    for (int i = 0; i < SERIAL_LINE_SIZE + 40; i++) serial_line_push(&line, 'x');
    TEST_ASSERT_NULL(feed("\n"));
    TEST_ASSERT_EQUAL_STRING("info", feed("info\n"));
}

int main(void) {
    UNITY_BEGIN();
    RUN_TEST(test_line_ends_at_newline);
    RUN_TEST(test_blank_lines_are_skipped);
    RUN_TEST(test_a_full_payload_fits);
    RUN_TEST(test_an_overlong_line_is_dropped_whole);
    return UNITY_END();
}
