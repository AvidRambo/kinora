// The region's first day of the week (1 Sunday, 2 Monday…), for the calendar's pages.
#import <Foundation/Foundation.h>

int nl_first_weekday(void) {
    return (int)[[NSCalendar currentCalendar] firstWeekday];
}
