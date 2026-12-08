fun bad(): Any {
    if (true) { class Hidden }
    return Hidden()
}
