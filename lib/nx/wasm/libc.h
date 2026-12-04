#ifndef NX_WASM_LIBC_H_
#define NX_WASM_LIBC_H_

#define TREE_SITTER_WASM_ASSERT_H_
#define assert(e) ((e) ? (void)0 : __builtin_trap())

static inline int isdigit(int c) { return c >= '0' && c <= '9'; }

static inline int strcmp(const char *a, const char *b) {
  while (*a && *a == *b) {
    a++;
    b++;
  }
  return *(const unsigned char *)a - *(const unsigned char *)b;
}

#endif
