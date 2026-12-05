#ifndef LARPER_UCIOPTION_PORT_H
#define LARPER_UCIOPTION_PORT_H

#include <cstddef>
#include <functional>
#include <optional>
#include <string>

namespace Stockfish {

class OptionsMap;

class Option {
   public:
    using OnChange = std::function<std::optional<std::string>(const Option&)>;

    Option() = default;
    explicit Option(OnChange) {}
    Option(bool value, OnChange = nullptr) :
        intValue(value ? 1 : 0),
        textValue(value ? "true" : "false") {}
    Option(const char* value, OnChange = nullptr) :
        textValue(value) {}
    Option(int value, int, int, OnChange = nullptr) :
        intValue(value) {}
    Option(const char*, const char* current, OnChange = nullptr) :
        textValue(current) {}

    Option& operator=(const std::string& value) {
        textValue = value;
        return *this;
    }

    operator int() const { return intValue; }
    operator std::string() const { return textValue; }
    bool operator==(const char* other) const { return textValue == other; }
    bool operator!=(const char* other) const { return textValue != other; }

   private:
    int         intValue  = 0;
    std::string textValue;
};

class OptionsMap {
   public:
    using InfoListener = std::function<void(std::optional<std::string>)>;

    void add_info_listener(InfoListener&&) {}

    const Option& operator[](const std::string& name) const {
        for (std::size_t i = 0; i < count_; ++i)
            if (entries_[i].name == name)
                return entries_[i].value;
        return fallback_;
    }

    void add(const std::string& name, const Option& option) {
        if (count_ < MAX_ENTRIES) {
            entries_[count_].name  = name;
            entries_[count_].value = option;
            ++count_;
        }
    }

    std::size_t count(const std::string& name) const {
        for (std::size_t i = 0; i < count_; ++i)
            if (entries_[i].name == name)
                return 1;
        return 0;
    }

   private:
    static constexpr std::size_t MAX_ENTRIES = 32;
    struct Entry {
        std::string name;
        Option      value;
    };
    Entry       entries_[MAX_ENTRIES];
    std::size_t count_ = 0;
    Option      fallback_;
};

}  // namespace Stockfish

#endif
