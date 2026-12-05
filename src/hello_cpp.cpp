#include "cpp_compat.h"
#include <algorithm>
#include <string>
#include <bits/basic_string.tcc>
#include <optional>
#include <vector>

extern "C" int printf(const char *format, ...);

int main() {
    std::vector<int> numbers = {5, 3, 1, 4, 2};
    std::sort(numbers.begin(), numbers.end());
    std::string text = "larper";
    text += " C++";
    std::optional<int> answer = 42;
    printf("cpp vector %d %d %d\n", numbers[0], numbers[2], numbers[4]);
    printf("cpp string %s %d\n", text.c_str(), (int)text.size());
    printf("cpp optional %d\n", answer.value());
    return 0;
}

template class std::basic_string<char>;
